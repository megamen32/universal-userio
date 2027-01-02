"""One private in-process pure core binding; no connector/effect authority."""
from __future__ import annotations

import importlib
from itertools import count
import json
import os
import sys
from types import BuiltinFunctionType, ModuleType
import uuid


def configured_read_evaluator():
    """Select once from trusted runtime configuration; never attempt fallback."""
    mode = os.environ.get("USERIO_CORE_READ_VALIDATION", "rust")
    if mode == "python":
        return None
    if mode != "rust":
        raise ValueError("invalid_core_read_validation")
    try:
        evaluate = importlib.import_module("_userio_core").evaluate
        if not callable(evaluate):
            raise TypeError("not callable")
    except Exception:
        raise RuntimeError("rust_core_binding_unavailable") from None
    return evaluate


class CoreBindingError(ValueError):
    """The selected pure evaluator did not return a valid correlated result."""

    def __init__(self):
        super().__init__("unknown")


def evaluate_result(evaluate, operation, payload):
    """One local request/response path shared by all migrated pure calls."""
    request_id = uuid.uuid4().hex
    try:
        raw = json.dumps({"version":1,"request_id":request_id,
                          "operation":operation,"input":payload},
                         ensure_ascii=False,allow_nan=False).encode("utf-8")
        response = evaluate(raw)
        if type(response) is not bytes:
            raise CoreBindingError()
        result = json.loads(response)
        if (type(result) is not dict or set(result) != {"version","request_id","ok","result"}
                or type(result["version"]) is not int or result["version"] != 1
                or result["request_id"] != request_id or result["ok"] is not True):
            raise CoreBindingError()
        return result["result"]
    except Exception:
        # Never report binder exceptions/payloads, which may contain private data.
        raise CoreBindingError() from None


def _native_companion_for(evaluate, companion_name):
    """Named object companion of the *same* selected native evaluator.

    The configured mode and callable are already fixed by the caller.
    Explicitly injected Python byte evaluators (including test fixtures) retain
    their existing contract; a genuine loaded extension cannot silently use
    the old byte path if its object companion is missing or malformed.
    """
    if evaluate is None:
        return None
    try:
        module = sys.modules.get("_userio_core")
        native_callable = (isinstance(evaluate, BuiltinFunctionType)
                           and getattr(evaluate, "__module__", None) == "_userio_core")
        if module is not None and getattr(module, "evaluate", None) is evaluate:
            companion = getattr(module, companion_name, None)
            if isinstance(evaluate, BuiltinFunctionType):
                # PyO3 registers these as C functions bound to the exact
                # imported module (wrap_pyfunction!(..., module)).
                if (not native_callable or getattr(module, "__name__", None) != "_userio_core"
                        or evaluate.__self__ is not module or evaluate.__name__ != "evaluate"
                        or not isinstance(companion, BuiltinFunctionType)
                        or companion.__self__ is not module
                        or companion.__module__ != "_userio_core"
                        or companion.__name__ != companion_name):
                    raise CoreBindingError()
                return module, companion
            if callable(companion):
                return module, companion
            if isinstance(module, ModuleType):
                raise CoreBindingError()
        elif native_callable:
            # The extension callable must remain correlated to its module,
            # not pick up a replacement module's evaluator or another path.
            raise CoreBindingError()
        return None
    except Exception:
        raise CoreBindingError() from None


def native_whatsapp_original_status_reader_for(evaluate):
    """Fixed private HTTP companion of the selected runtime, not a pure command."""
    selected = _native_companion_for(evaluate, "whatsapp_original_status")
    return selected[1] if selected is not None else None


def native_whatsapp_text_sender_for(evaluate):
    """Fixed private original draft effect of the same selected runtime."""
    selected = _native_companion_for(evaluate, "whatsapp_text_send")
    return selected[1] if selected is not None else None


def native_vk_history_reader_for(evaluate):
    selected = _native_companion_for(evaluate, "vk_history")
    return selected[1] if selected is not None else None


def native_telegram_source_reply_sender_for(evaluate):
    selected = _native_companion_for(evaluate, "telegram_source_reply")
    return selected[1] if selected is not None else None


def native_telegram_reconcile_for(evaluate):
    selected = _native_companion_for(evaluate, "telegram_reconcile")
    return selected[1] if selected is not None else None


def native_sms_original_status_reader_for(evaluate):
    """Fixed private SMS journal GET companion of the selected runtime."""
    selected = _native_companion_for(evaluate, "sms_original_status")
    return selected[1] if selected is not None else None


def native_sms_inbound_reader_for(evaluate):
    """Fixed private SMS inbound polling companion of the selected runtime."""
    selected = _native_companion_for(evaluate, "sms_inbound")
    return selected[1] if selected is not None else None


def native_sms_history_reader_for(evaluate):
    """Fixed private gateway-account SMS history companion."""
    selected = _native_companion_for(evaluate, "sms_history")
    return selected[1] if selected is not None else None


def native_matrix_original_timeline_reader_for(evaluate):
    """Fixed private Matrix original transaction timeline GET companion."""
    selected = _native_companion_for(evaluate, "matrix_original_timeline")
    return selected[1] if selected is not None else None


def native_matrix_sync_reader_for(evaluate):
    """Fixed private Matrix sync companion of the selected runtime."""
    selected = _native_companion_for(evaluate, "matrix_sync")
    return selected[1] if selected is not None else None


def native_matrix_gap_reader_for(evaluate):
    """Fixed private selected Matrix room gap companion."""
    selected = _native_companion_for(evaluate, "matrix_gap")
    return selected[1] if selected is not None else None


def native_archive_header_reader_for(evaluate):
    """Fixed local same-open track companion; no path or recording authority."""
    selected = _native_companion_for(evaluate, "archive_track_header")
    return selected[1] if selected is not None else None


def native_matrix_text_sender_for(evaluate):
    selected = _native_companion_for(evaluate, "matrix_text_send")
    return selected[1] if selected is not None else None


def native_speech_wav_decode_for(evaluate):
    """Fixed decode of already loaded speech WAV bytes."""
    selected = _native_companion_for(evaluate, "speech_wav_decode")
    return selected[1] if selected is not None else None


def native_speech_pcm_resample_for(evaluate):
    """Fixed streaming resampling of existing mono PCM16 bytes."""
    selected = _native_companion_for(evaluate, "speech_pcm_resample")
    return selected[1] if selected is not None else None


def native_speech_pcm_quality_for(evaluate):
    """Fixed speech readiness validation of the existing 8k copy."""
    selected = _native_companion_for(evaluate, "speech_pcm_quality")
    return selected[1] if selected is not None else None


def native_voice_llm_reply_http_for(evaluate):
    """Fixed host-selected raw voice one-shot generation, no tools."""
    selected = _native_companion_for(evaluate, "voice_llm_reply_http")
    return selected[1] if selected is not None else None


def native_voice_llm_warm_http_for(evaluate):
    """Fixed existing Ollama voice startup warm request."""
    selected = _native_companion_for(evaluate, "voice_llm_warm_http")
    return selected[1] if selected is not None else None


def native_speech_minimax_tts_http_for(evaluate):
    """Fixed configured MiniMax one-shot TTS JSON POST."""
    selected = _native_companion_for(evaluate, "speech_minimax_tts_http")
    return selected[1] if selected is not None else None


def native_speech_qwen_site_http_for(evaluate):
    """Fixed direct qwen-site form POST and same-origin asset GET."""
    selected = _native_companion_for(evaluate, "speech_qwen_site_http")
    return selected[1] if selected is not None else None


def native_speech_warm_tts_http_for(evaluate):
    """Fixed direct warm TTS form POST from existing voice configuration."""
    selected = _native_companion_for(evaluate, "speech_warm_tts_http")
    return selected[1] if selected is not None else None


def native_speech_stt_http_stream_for(evaluate):
    """Fixed direct incremental STT stream from existing voice configuration."""
    selected = _native_companion_for(evaluate, "speech_stt_http_stream")
    return selected[1] if selected is not None else None


def native_speech_stt_http_for(evaluate):
    """Fixed direct nonstreaming STT POST from existing voice configuration."""
    selected = _native_companion_for(evaluate, "speech_stt_http")
    return selected[1] if selected is not None else None


def native_voice_recognition_state_for(evaluate):
    """Fixed per-call serial recognition state, no provider access."""
    selected = _native_companion_for(evaluate, "voice_recognition_state")
    return selected[1] if selected is not None else None


def native_voice_incoming_media_for(evaluate):
    """Fixed per-call incoming media classifier and redaction/resampling state."""
    selected = _native_companion_for(evaluate, "voice_incoming_media")
    return selected[1] if selected is not None else None


def native_voice_playback_packetizer_for(evaluate):
    """Fixed process-local frame producer for the existing playback writer."""
    selected = _native_companion_for(evaluate, "voice_playback_packetizer")
    return selected[1] if selected is not None else None


def native_speech_wait_manifest_for(evaluate):
    """Fixed decoder for the existing operator-owned wait-bank manifest."""
    selected = _native_companion_for(evaluate, "speech_wait_manifest")
    return selected[1] if selected is not None else None


def native_voice_fixed_speech_cache_for(evaluate):
    """Fixed process-local prepared speech asset cache."""
    selected = _native_companion_for(evaluate, "voice_fixed_speech_cache")
    return selected[1] if selected is not None else None


def native_voice_prepared_registry_for(evaluate):
    """Fixed factory for existing voice producer's prepared registry."""
    selected = _native_companion_for(evaluate, "voice_prepared_registry")
    return selected[1] if selected is not None else None


def native_voice_gateway_lifecycle_for(evaluate):
    """Fixed factory for the existing gateway's private lifecycle state."""
    selected = _native_companion_for(evaluate, "voice_gateway_lifecycle")
    return selected[1] if selected is not None else None


def native_voice_recognized_segments_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_recognized_segments")
    return selected[1] if selected is not None else None


def native_voice_transcription_cursor_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_transcription_cursor")
    return selected[1] if selected is not None else None


def native_voice_digital_silence_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_digital_silence")
    return selected[1] if selected is not None else None


def native_voice_transcription_complete_for(evaluate):
    """Fixed worker terminal transcription reconciliation."""
    selected = _native_companion_for(evaluate, "voice_transcription_complete")
    return selected[1] if selected is not None else None


def native_voice_transcription_claim_for(evaluate):
    """Fixed durable transcription submission decision companions."""
    reserve = _native_companion_for(evaluate, "voice_transcription_reserve")
    fail = _native_companion_for(evaluate, "voice_transcription_fail")
    return (reserve[1], fail[1]) if reserve is not None and fail is not None else None


def native_voice_recording_close_for(evaluate):
    """Fixed per-call recorder finalization and transcription custody."""
    selected = _native_companion_for(evaluate, "voice_recording_close")
    return selected[1] if selected is not None else None


def native_voice_turn_playback_gate_for(evaluate):
    """Fixed per-call pending and confirmed-stop state factory."""
    selected = _native_companion_for(evaluate, "voice_turn_playback_gate")
    return selected[1] if selected is not None else None


def native_voice_session_policy_for(evaluate):
    """Fixed policy after original consumed prepared session receipt."""
    selected = _native_companion_for(evaluate, "voice_session_policy")
    return selected[1] if selected is not None else None


def native_voice_secretary_call_readback_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_secretary_call_readback")
    return selected[1] if selected is not None else None


def native_voice_engine_plan_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_engine_plan")
    return selected[1] if selected is not None else None


def native_voice_worker_boot_route_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_worker_boot_route")
    return selected[1] if selected is not None else None


def native_voice_question_utterance_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_question_utterance")
    return selected[1] if selected is not None else None


def native_voice_question_admission_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_question_admission")
    return selected[1] if selected is not None else None


def native_voice_question_readback_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_question_readback")
    return selected[1] if selected is not None else None


def native_voice_question_receipt_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_question_receipt")
    return selected[1] if selected is not None else None


def native_voice_question_custody_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_question_custody")
    return selected[1] if selected is not None else None


def native_voice_terminal_plan_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_terminal_plan")
    return selected[1] if selected is not None else None


def native_voice_event_subscribers_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_event_subscribers")
    return selected[1] if selected is not None else None


def native_voice_vad_detector_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_vad_detector")
    return selected[1] if selected is not None else None


def native_voice_recognition_quality_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_recognition_quality")
    return selected[1] if selected is not None else None


def native_voice_hangup_request_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_hangup_request")
    return selected[1] if selected is not None else None


def native_voice_reasoning_mode_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_reasoning_mode")
    return selected[1] if selected is not None else None


def native_voice_recognition_batch_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_recognition_batch")
    return selected[1] if selected is not None else None


def native_voice_turn_stream_state_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_turn_stream_state")
    return selected[1] if selected is not None else None


def native_voice_speech_chunk_budget_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_speech_chunk_budget")
    return selected[1] if selected is not None else None


def native_voice_phrase_cut_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_phrase_cut")
    return selected[1] if selected is not None else None


def native_voice_sdk_prompt_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_sdk_prompt")
    return selected[1] if selected is not None else None


def native_voice_sdk_turn_lifecycle_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_sdk_turn_lifecycle")
    return selected[1] if selected is not None else None


def native_voice_command_queue_for(evaluate):
    append = _native_companion_for(evaluate, "voice_command_queue_append")
    complete = _native_companion_for(evaluate, "voice_command_queue_complete")
    return (append[1],complete[1]) if append is not None and complete is not None else None


def native_telegram_connector_rpc_for(evaluate):
    selected = _native_companion_for(evaluate, "telegram_connector_rpc")
    return selected[1] if selected is not None else None


def native_voice_matrix_crypto_response_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_matrix_crypto_response")
    return selected[1] if selected is not None else None


def native_voice_transport_frame_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_transport_frame")
    return selected[1] if selected is not None else None


def native_voice_control_request_for(evaluate):
    """Fixed typed dispatch of the existing admitted private control line."""
    selected = _native_companion_for(evaluate, "voice_control_request")
    return selected[1] if selected is not None else None


def native_voice_incoming_caller_for(evaluate):
    """Fixed parse of a host listener's observed line; no admission proof."""
    selected = _native_companion_for(evaluate, "voice_incoming_caller")
    return selected[1] if selected is not None else None


def native_archive_recording_packets_for(evaluate):
    """Fixed pure packet observation in the selected runtime."""
    selected = _native_companion_for(evaluate, "archive_recording_packets")
    return selected[1] if selected is not None else None


def native_archive_track_writer_for(evaluate):
    """Fixed local producer on an already-owned reserved track descriptor."""
    selected = _native_companion_for(evaluate, "archive_track_writer")
    return selected[1] if selected is not None else None


def native_sms_text_sender_for(evaluate):
    selected = _native_companion_for(evaluate, "sms_text_send")
    return selected[1] if selected is not None else None


def native_voice_sdk_history_reader_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_sdk_history_read")
    return selected[1] if selected is not None else None


def native_voice_sdk_history_writer_for(evaluate):
    selected = _native_companion_for(evaluate, "voice_sdk_history_write")
    return selected[1] if selected is not None else None


def native_archive_artifact_writer_for(evaluate):
    """Fixed local same-open transcription artifact effect under archive quota."""
    selected = _native_companion_for(evaluate, "archive_artifact_write")
    return selected[1] if selected is not None else None


def native_archive_manifest_writer_for(evaluate):
    """Fixed local same-open manifest temp write under original quota guard."""
    selected = _native_companion_for(evaluate, "archive_manifest_write")
    return selected[1] if selected is not None else None


def native_archive_track_reserver_for(evaluate):
    """Fixed reservation effect; original producer retains archive quota lock."""
    selected = _native_companion_for(evaluate, "archive_track_reserve")
    return selected[1] if selected is not None else None


def native_batch_evaluator_for(evaluate):
    selected = _native_companion_for(evaluate, "evaluate_batch")
    return selected[1] if selected is not None else None


# A single genuine selected extension binding per process. Cache identities,
# never payloads; a replacement module or companion must fail closed even
# after the first validated contact call.
_native_contact_binding = None


def native_contact_evaluator_for(evaluate):
    global _native_contact_binding
    try:
        cached = _native_contact_binding
        if cached is not None and cached[0] is evaluate:
            _, module, companion = cached
            if (sys.modules.get("_userio_core") is not module
                    or getattr(module, "evaluate", None) is not evaluate
                    or getattr(module, "evaluate_contact", None) is not companion):
                raise CoreBindingError()
            return companion
        selected = _native_companion_for(evaluate, "evaluate_contact")
        if selected is None:
            return None
        module, companion = selected
        if isinstance(evaluate, BuiltinFunctionType):
            if (sys.modules.get("_userio_core") is not module
                    or getattr(module, "evaluate", None) is not evaluate
                    or getattr(module, "evaluate_contact", None) is not companion):
                raise CoreBindingError()
            _native_contact_binding = evaluate, module, companion
        return companion
    except Exception:
        raise CoreBindingError() from None


def _checked_object_response(row, request_id):
    if (type(row) is not dict or not all(type(key) is str for key in row)
            or set(row) != {"version", "request_id", "ok", "result"}
            or type(row["version"]) is not int or row["version"] != 1
            or type(row["request_id"]) is not str or row["request_id"] != request_id
            or row["ok"] is not True
            or type(row["result"]) not in (dict, list, str, int, float, bool, type(None))):
        raise CoreBindingError()
    return row["result"]


# This ID only correlates one synchronous pure local projection response.
# It is not a provider, idempotency, authorization, or persisted identity.
# Use a fresh process namespace with an atomic CPython count iterator.
# Fork inherits module state: explicitly reseed before the child can use it.
_contact_request_prefix = None
_contact_request_sequence = count()


def _reset_contact_request_ids():
    global _contact_request_prefix, _contact_request_sequence
    # Fail closed if reseeding the forked child fails; never reuse parent IDs.
    _contact_request_prefix = None
    _contact_request_sequence = count()
    try:
        _contact_request_prefix = f"contact-{os.getpid()}-{uuid.uuid4().hex}"
    except Exception:
        # Keep module import and unrelated paths available. The direct contact
        # invocation reports the usual generic refusal without using old IDs.
        return


_reset_contact_request_ids()
if hasattr(os, "register_at_fork"):
    os.register_at_fork(after_in_child=_reset_contact_request_ids)


def evaluate_direct_contact(evaluate_one, account_ref, requested_username, result):
    """One typed call, one correlated object result, never retry another ABI."""
    try:
        if _contact_request_prefix is None:
            raise CoreBindingError()
        request_id = f"{_contact_request_prefix}-{next(_contact_request_sequence)}"
        row = evaluate_one(request_id, account_ref, requested_username, result)
        return _checked_object_response(row, request_id)
    except Exception:
        raise CoreBindingError() from None


def evaluate_batch(evaluate_many, calls):
    """Call the private object batch binding once; reject an invalid whole batch.

    Each entry has the same v1 request/result envelope as evaluate_result.
    The native object boundary owns JSON-compatible value marshalling; the
    facade verifies each correlated response and returns results in call order.
    Never retry a batch as individual calls or select the Python reference.
    """
    try:
        if type(calls) is not list or not 1 <= len(calls) <= 4096:
            raise CoreBindingError()
        requests = []
        request_ids = []
        for call in calls:
            if type(call) is not tuple or len(call) != 2 or type(call[0]) is not str:
                raise CoreBindingError()
            operation, payload = call
            request_id = uuid.uuid4().hex
            request_ids.append(request_id)
            requests.append({"version": 1, "request_id": request_id,
                             "operation": operation, "input": payload})
        response = evaluate_many(requests)
        if type(response) is not list or len(response) != len(request_ids):
            raise CoreBindingError()
        results = []
        for request_id, row in zip(request_ids, response):
            results.append(_checked_object_response(row, request_id))
        return results
    except Exception:
        # Never leak an evaluator exception or its potentially private request.
        raise CoreBindingError() from None


def valid_read(evaluate, operation, payload):
    """Use only the correlated, typed result; errors are invalid, not fallback."""
    try:
        outcome = evaluate_result(evaluate, operation, payload)
        return type(outcome) is dict and set(outcome) == {"valid"} and outcome["valid"] is True
    except CoreBindingError:
        return False


def store_read_evaluator(store):
    """The registry's selected evaluator is composed once into the shared store."""
    return getattr(store, "_core_read_evaluator", None)
