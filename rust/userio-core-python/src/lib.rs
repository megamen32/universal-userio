//! Local, private ABI3 bindings. The Rust core owns all pure semantics.
use pyo3::{
    exceptions::PyValueError,
    prelude::*,
    types::{PyBool, PyBytes, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple},
    IntoPyObjectExt,
};
use serde_json::{Map, Number, Value};
#[cfg(unix)]
mod archive_track_fd;
#[cfg(unix)]
#[path = "archive_track_writer.rs"]
mod archive_track_writer_impl;
#[cfg(unix)]
mod archive_track_reservation;
#[cfg(unix)]
mod archive_manifest_writer;
#[cfg(unix)]
mod archive_manifest_writer_binding;
#[cfg(unix)]
use archive_manifest_writer_binding::{archive_artifact_write,archive_manifest_write,voice_sdk_history_write,voice_sdk_history_read};
#[path = "archive_recording_packets.rs"]
mod archive_recording_packet_core;
mod archive_recording_packets_binding;
use archive_recording_packets_binding::archive_recording_packets;
#[cfg(test)]
mod archive_recording_packets_tests;
mod message_projection;
mod voice_secretary_call_readback_binding;
use voice_secretary_call_readback_binding::voice_secretary_call_readback;
mod voice_engine_plan_binding;
use voice_engine_plan_binding::voice_engine_plan;
mod voice_worker_boot_route_binding;
use voice_worker_boot_route_binding::{voice_worker_boot_route,NativeVoiceWorkerBootRoute};
mod voice_question_utterance_binding;
use voice_question_utterance_binding::{voice_question_utterance,NativeVoiceQuestionUtterance};
mod voice_question_admission_binding;
use voice_question_admission_binding::voice_question_admission;
mod voice_question_readback_binding;
use voice_question_readback_binding::voice_question_readback;
mod voice_question_receipt_binding;
use voice_question_receipt_binding::voice_question_receipt;
mod voice_question_custody_binding;
use voice_question_custody_binding::{voice_question_custody,NativeVoiceQuestionCustody};
mod voice_terminal_plan_binding;
use voice_terminal_plan_binding::voice_terminal_plan;
mod voice_event_subscribers_binding;
use voice_event_subscribers_binding::{voice_event_subscribers,NativeVoiceEventSubscribers};
mod voice_vad_detector_binding;
use voice_vad_detector_binding::{voice_vad_detector,NativeVoiceVadDetector};
mod voice_recognition_quality_binding;
use voice_recognition_quality_binding::voice_recognition_quality;
mod voice_hangup_request_binding;
use voice_hangup_request_binding::voice_hangup_request;
mod voice_reasoning_mode_binding;
use voice_reasoning_mode_binding::voice_reasoning_mode;
mod voice_recognition_batch_binding;
use voice_recognition_batch_binding::voice_recognition_batch;
mod voice_turn_stream_state_binding;
use voice_turn_stream_state_binding::{voice_turn_stream_state,NativeVoiceTurnStreamState};
mod voice_speech_chunk_budget_binding;
use voice_speech_chunk_budget_binding::{voice_speech_chunk_budget,NativeVoiceSpeechChunkBudget};
mod voice_sdk_prompt_binding;
use voice_sdk_prompt_binding::voice_sdk_prompt;
mod voice_sdk_turn_lifecycle_binding;
use voice_sdk_turn_lifecycle_binding::{voice_sdk_turn_lifecycle,NativeVoiceSdkTurnLifecycle};
mod telegram_connector_rpc_binding;
use telegram_connector_rpc_binding::{telegram_connector_rpc,NativeTelegramConnectorRpc};
mod voice_transcription_segments_binding;
use voice_transcription_segments_binding::voice_recognized_segments;
mod voice_transcription_chunk_binding;
use voice_transcription_chunk_binding::{voice_transcription_cursor, voice_digital_silence, NativeVoiceTranscriptionCursor};
mod voice_recording_close_binding;
use voice_recording_close_binding::{voice_recording_close, NativeVoiceRecordingClose};
mod voice_turn_playback_gate_binding;
use voice_turn_playback_gate_binding::{voice_turn_playback_gate,NativeVoiceTurnPlaybackGate};
mod voice_gateway_lifecycle_binding;
mod voice_prepared_registry_binding;
mod voice_speech_pcm_binding;
mod voice_fixed_assets_binding;
mod voice_playback_packetizer_binding;
mod voice_incoming_media_binding;
mod voice_recognition_state_binding;
use voice_recognition_state_binding::{voice_recognition_state, NativeRecognitionState};
use voice_incoming_media_binding::{voice_incoming_media, NativeIncomingMedia};
use voice_playback_packetizer_binding::{voice_playback_packetizer, NativePlaybackPacketizer};
use voice_fixed_assets_binding::{voice_fixed_speech_cache, NativeFixedSpeechCache, speech_wait_manifest};
use voice_speech_pcm_binding::{speech_wav_decode, speech_pcm_quality, speech_pcm_resample};
use voice_prepared_registry_binding::{voice_prepared_registry, NativeVoicePreparedRegistry};
use voice_gateway_lifecycle_binding::{voice_gateway_lifecycle, NativeVoiceGatewayLifecycle};
use message_projection::evaluate_message_pairs;

// A bounded batch of the existing v1 envelopes, not a new domain command.
const MAX_BATCH: usize = 4096;
const MAX_DEPTH: usize = 127;

fn invalid_request() -> PyErr {
    PyValueError::new_err("invalid_core_request")
}

// Only plain builtin JSON-compatible values. Never call arbitrary Python
// conversion hooks, coerce booleans to numbers, or normalize object keys.
// Depth also bounds cycles without walking an arbitrary object graph.
fn from_python(value: &Bound<'_, PyAny>, depth: usize) -> PyResult<Value> {
    if depth > MAX_DEPTH {
        return Err(invalid_request());
    }
    if value.is_none() {
        return Ok(Value::Null);
    }
    if let Ok(value) = value.cast_exact::<PyString>() {
        return Ok(Value::String(
            value.to_str().map_err(|_| invalid_request())?.to_owned(),
        ));
    }
    if let Ok(value) = value.cast_exact::<PyBool>() {
        return Ok(Value::Bool(value.is_true()));
    }
    if let Ok(value) = value.cast_exact::<PyInt>() {
        if let Ok(n) = value.extract::<i64>() {
            return Ok(Value::Number(Number::from(n)));
        }
        if let Ok(n) = value.extract::<u64>() {
            return Ok(Value::Number(Number::from(n)));
        }
        // serde_json's existing wire parser owns out-of-range numeric semantics.
        // Exact builtin int formatting does not invoke user hooks.
        return serde_json::from_str(
            value
                .str()
                .map_err(|_| invalid_request())?
                .to_str()
                .map_err(|_| invalid_request())?,
        )
        .map_err(|_| invalid_request());
    }
    if let Ok(value) = value.cast_exact::<PyFloat>() {
        if !value.value().is_finite() {
            return Err(invalid_request());
        }
        // Preserve the wire parser's decimal-to-f64 rounding, including
        // negative zero. Floats are uncommon in the hot projection paths.
        return serde_json::from_str(
            value
                .repr()
                .map_err(|_| invalid_request())?
                .to_str()
                .map_err(|_| invalid_request())?,
        )
        .map_err(|_| invalid_request());
    }
    if let Ok(value) = value.cast_exact::<PyDict>() {
        let mut object = Map::new();
        for (key, item) in value.iter() {
            let key = key
                .cast_exact::<PyString>()
                .map_err(|_| invalid_request())?;
            let key = key.to_str().map_err(|_| invalid_request())?.to_owned();
            object.insert(key, from_python(&item, depth + 1)?);
        }
        return Ok(Value::Object(object));
    }
    if let Ok(value) = value.cast_exact::<PyList>() {
        return value
            .iter()
            .map(|item| from_python(&item, depth + 1))
            .collect::<PyResult<Vec<_>>>()
            .map(Value::Array);
    }
    if let Ok(value) = value.cast_exact::<PyTuple>() {
        return value
            .iter()
            .map(|item| from_python(&item, depth + 1))
            .collect::<PyResult<Vec<_>>>()
            .map(Value::Array);
    }
    Err(invalid_request())
}

fn to_python<'py>(py: Python<'py>, value: Value) -> PyResult<Bound<'py, PyAny>> {
    match value {
        Value::Null => Ok(py.None().into_bound(py)),
        Value::Bool(v) => v.into_bound_py_any(py),
        Value::String(v) => v.into_bound_py_any(py),
        Value::Number(v) => {
            if let Some(n) = v.as_i64() {
                n.into_bound_py_any(py)
            } else if let Some(n) = v.as_u64() {
                n.into_bound_py_any(py)
            } else {
                v.as_f64()
                    .ok_or_else(|| PyValueError::new_err("invalid_core_response"))?
                    .into_bound_py_any(py)
            }
        }
        Value::Array(values) => {
            let result = PyList::empty(py);
            for item in values {
                result.append(to_python(py, item)?)?;
            }
            Ok(result.into_any())
        }
        Value::Object(values) => {
            let result = PyDict::new(py);
            for (key, item) in values {
                result.set_item(key, to_python(py, item)?)?;
            }
            Ok(result.into_any())
        }
    }
}

#[pyfunction]
fn evaluate<'py>(py: Python<'py>, raw: &Bound<'py, PyBytes>) -> PyResult<Bound<'py, PyBytes>> {
    let request = serde_json::from_slice(raw.as_bytes())
        .map_err(|_| PyValueError::new_err("invalid_core_request"))?;
    let result = userio_core::command::execute_pure(&request);
    let response =
        serde_json::to_vec(&result).map_err(|_| PyValueError::new_err("invalid_core_response"))?;
    Ok(PyBytes::new(py, &response))
}

// Borrow only exact, already validated Python strings. Missing/non-string
// domain fields are handled by the same typed core as the JSON command.
fn plain_string<'a>(value: Option<&'a Bound<'_, PyAny>>) -> Option<&'a str> {
    value?.cast_exact::<PyString>().ok()?.to_str().ok()
}

fn validate_plain_keys(object: &Bound<'_, PyDict>) -> PyResult<()> {
    for (key, _) in object.iter() {
        key.cast_exact::<PyString>()
            .map_err(|_| invalid_request())?
            .to_str()
            .map_err(|_| invalid_request())?;
    }
    Ok(())
}

// Fast path for the exact existing contact command only. Shape or type cases
// outside the common form retain the generic v1 implementation, including its
// correlated error encoding. No account discovery or effect dispatch is added.
fn contact_object_response<'py>(
    py: Python<'py>,
    request: &Bound<'py, PyAny>,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    let Ok(request) = request.cast_exact::<PyDict>() else {
        return Ok(None);
    };
    if request.len() != 4 {
        return Ok(None);
    }
    // Reject non-plain keys BEFORE lookup: dict lookup must never invoke
    // equality/hash hooks on an unsupported Python key object.
    validate_plain_keys(request)?;
    let (Some(version), Some(id), Some(operation), Some(input)) = (
        request.get_item("version")?,
        request.get_item("request_id")?,
        request.get_item("operation")?,
        request.get_item("input")?,
    ) else {
        return Ok(None);
    };
    let Some(id) = plain_string(Some(&id)) else {
        return Ok(None);
    };
    if version
        .cast_exact::<PyInt>()
        .ok()
        .and_then(|v| v.extract::<u64>().ok())
        != Some(1)
        || id.is_empty()
        || id.chars().count() > 512
        || plain_string(Some(&operation)) != Some("contact.telegram_projection")
    {
        return Ok(None);
    }
    let Ok(input) = input.cast_exact::<PyDict>() else {
        return Ok(None);
    };
    if input.len() != 3 {
        return Ok(None);
    }
    validate_plain_keys(input)?;
    let (Some(account), Some(requested), Some(result)) = (
        input.get_item("account_ref")?,
        input.get_item("requested_username")?,
        input.get_item("result")?,
    ) else {
        return Ok(None);
    };
    let (Some(account), Some(requested)) =
        (plain_string(Some(&account)), plain_string(Some(&requested)))
    else {
        return Ok(None);
    };
    let Ok(result) = result.cast_exact::<PyDict>() else {
        return Ok(None);
    };

    Ok(Some(contact_response(py, id, account, requested, result)?))
}

// Shared exact contact object projection. Both ABI entry points retain the
// same graph validation, core algorithm and correlated result envelope.
fn contact_response<'py>(
    py: Python<'py>,
    id: &str,
    account: &str,
    requested: &str,
    result: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyAny>> {
    use userio_core::contact_projection::{project, ContactFields};

    // Preserve generic graph validation even for unused provider metadata.
    // Common exact strings are validated without allocating a serde value;
    // all other values use the existing recursive validator/converter at
    // their original envelope depth. No unsupported graph is silently dropped.
    // Collect only the five domain fields while validating the complete graph.
    // Avoid a second traversal through Python's hash lookup API. Exact keys
    // are compared as validated Rust strings, never through Python key hooks.
    let (mut peer, mut username, mut name, mut account_ref, mut account_id) =
        (None, None, None, None, None);
    for (key, value) in result.iter() {
        let key = key
            .cast_exact::<PyString>()
            .map_err(|_| invalid_request())?
            .to_str()
            .map_err(|_| invalid_request())?;
        if let Ok(value) = value.cast_exact::<PyString>() {
            value.to_str().map_err(|_| invalid_request())?;
        } else if !value.is_none() && value.cast_exact::<PyBool>().is_err() {
            from_python(&value, 3)?;
        }
        match key {
            "peer_id" => peer = Some(value),
            "username" => username = Some(value),
            "name" => name = Some(value),
            "account_ref" => account_ref = Some(value),
            "account_id" => account_id = Some(value),
            _ => {}
        }
    }
    let name = match name.as_ref() {
        None => Some(None),
        Some(value) if value.is_none() => Some(None),
        Some(value) => plain_string(Some(value)).map(Some),
    };
    let account_matches = [account_ref.as_ref(), account_id.as_ref()]
        .into_iter()
        .all(|value| value.is_none() || plain_string(value) == Some(account));
    let fields = ContactFields {
        peer: plain_string(peer.as_ref()),
        username: plain_string(username.as_ref()),
        name,
        account_matches,
    };
    let response = PyDict::new(py);
    response.set_item("version", 1)?;
    response.set_item("request_id", id)?;
    match project(account, requested, Some(fields)) {
        Err(code) => {
            response.set_item("ok", false)?;
            let error = PyDict::new(py);
            error.set_item("code", code)?;
            response.set_item("error", error)?;
        }
        Ok(value) => {
            response.set_item("ok", true)?;
            let result = PyDict::new(py);
            result.set_item("valid", value.is_some())?;
            if let Some(value) = value {
                result.set_item("peer_id", value.peer)?;
                result.set_item("username", value.username)?;
                result.set_item("display_name", value.display_name.as_ref())?;
            }
            response.set_item("result", result)?;
        }
    }
    Ok(response.into_any())
}

// The selected single-contact consumer avoids a generic singleton batch.
// Strict plain types and explicit correlated error handling remain required.
#[pyfunction]
fn evaluate_contact<'py>(
    py: Python<'py>,
    request_id: &Bound<'py, PyAny>,
    account: &Bound<'py, PyAny>,
    requested: &Bound<'py, PyAny>,
    result: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let id = plain_string(Some(request_id)).ok_or_else(invalid_request)?;
    if id.is_empty() || id.chars().count() > 512 {
        return Err(invalid_request());
    }
    let account = plain_string(Some(account)).ok_or_else(invalid_request)?;
    let requested = plain_string(Some(requested)).ok_or_else(invalid_request)?;
    let result = result.cast_exact::<PyDict>().map_err(|_| invalid_request())?;
    contact_response(py, id, account, requested, result)
}

/// Evaluate independent v1 requests in order using the existing pure
/// allowlist. Logical errors retain their own correlated envelopes; invalid
/// Python object graphs abort the call with no partial result.
#[pyfunction]
fn evaluate_batch<'py>(
    py: Python<'py>,
    requests: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyList>> {
    let requests = requests
        .cast_exact::<PyList>()
        .map_err(|_| invalid_request())?;
    if requests.is_empty() || requests.len() > MAX_BATCH {
        return Err(invalid_request());
    }
    let responses = PyList::empty(py);
    for request in requests.iter() {
        // Keep one request/result in Rust memory at a time; effects are never
        // performed within this command boundary.
        request
            .cast_exact::<PyDict>()
            .map_err(|_| invalid_request())?;
        // The selected contact consumer makes exactly one independent call.
        // Leave the generic multi-operation path untouched.
        if requests.len() == 1 {
            if let Some(response) = contact_object_response(py, &request)? {
                responses.append(response)?;
                continue;
            }
        }
        let request = from_python(&request, 0)?;
        responses.append(
            to_python(py, userio_core::command::execute_pure(&request))
                .map_err(|_| PyValueError::new_err("invalid_core_response"))?,
        )?;
    }
    Ok(responses)
}

#[cfg(unix)]
fn duplicate_archive_fileio(
    py: Python<'_>,
    stream: &Bound<'_, PyAny>,
) -> PyResult<Option<std::fs::File>> {
    use std::{fs::File, os::fd::FromRawFd};
    // Exact builtin FileIO returned by fdopen(buffering=0); no arbitrary
    // fileno hook, raw integer descriptor input, or path authority.
    let fileio = PyModule::import(py, "_io")?.getattr("FileIO")?;
    if !stream.get_type().is(&fileio) {
        return Err(invalid_request());
    }
    let fd: i32 = stream.call_method0("fileno")?.extract()?;
    if fd < 0 {
        return Err(invalid_request());
    }
    // The exact FileIO and GIL stay held. Duplicate atomically with
    // close-on-exec rather than borrowing/owning the caller descriptor.
    // fcntl accepts any integer fd and refuses a closed descriptor.
    let duplicate = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if duplicate < 0 {
        Ok(None)
    } else {
        // SAFETY: successful F_DUPFD_CLOEXEC returns a fresh owned fd.
        Ok(Some(unsafe { File::from_raw_fd(duplicate) }))
    }
}

#[cfg(unix)]
fn duplicate_writable_archive_fileio(
    py: Python<'_>,
    stream: &Bound<'_, PyAny>,
) -> PyResult<Option<std::fs::File>> {
    use std::os::fd::AsRawFd;
    let Some(file) = duplicate_archive_fileio(py, stream)? else {
        return Ok(None);
    };
    // Existing exclusive tracks are writable and non-append. Linux append
    // mode would otherwise make positioned output ignore the reserved offset.
    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 || flags & libc::O_APPEND != 0
        || flags & libc::O_ACCMODE == libc::O_RDONLY
    {
        return Ok(None);
    }
    Ok(Some(file))
}

/// Local same-open WAV metadata reader. No path, permission, archive identity,
/// caller impersonation, or media bytes are returned. The existing caller
/// keeps its directory/name and archive ownership checks.
#[pyfunction]
fn archive_track_header<'py>(
    py: Python<'py>,
    stream: &Bound<'py, PyAny>,
    manifest_rate: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let rate = if manifest_rate.is_none() {
        None
    } else {
        Some(manifest_rate.cast_exact::<PyInt>()
            .map_err(|_| invalid_request())?.extract::<u32>()
            .map_err(|_| invalid_request())?)
    };
    let invalid = || serde_json::json!({"valid":false,"frames":0,"pcm_bytes":0});
    #[cfg(unix)]
    let result = {
        let observed = duplicate_archive_fileio(py, stream)?.and_then(|owned| {
            archive_track_fd::read_header(&owned, rate).ok().flatten()
        });
        if let Some(obs) = observed {
            let response = userio_core::command::execute_pure(&serde_json::json!({
                "version":1,"request_id":"archive_track_header","operation":"archive.decode_wav_header",
                "input":{"header":obs.header.to_vec(),"initial_file_bytes":obs.initial_file_bytes,
                         "manifest_rate":rate},
            }));
            response.get("result").cloned().unwrap_or_else(invalid)
        } else {
            invalid()
        }
    };
    #[cfg(not(unix))]
    let result = {
        let _ = (stream, rate);
        invalid()
    };
    to_python(py, result)
}

/// Native owned WAV output driver; the original caller retains exclusive
/// archive creation, permissions, quota reservation and manifest publication.
#[cfg(unix)]
#[pyclass]
struct NativeArchiveTrackWriter {
    writer: archive_track_writer_impl::TrackWriter,
}

#[cfg(unix)]
#[pymethods]
impl NativeArchiveTrackWriter {
    fn writeframesraw(&mut self, pcm: &Bound<'_, PyBytes>) -> PyResult<()> {
        self.writer.append(pcm.as_bytes()).map_err(|_| {
            pyo3::exceptions::PyRuntimeError::new_err("native_archive_track_write_failed")
        })
    }

    fn finish_reserved(
        &mut self,
        frames: &Bound<'_, PyAny>,
        reservation: &Bound<'_, PyAny>,
    ) -> PyResult<u64> {
        let count = |value: &Bound<'_, PyAny>| {
            value.cast_exact::<PyInt>().map_err(|_| invalid_request())?
                .extract::<u64>().map_err(|_| invalid_request())
        };
        self.writer.finish_reserved(count(frames)?, count(reservation)?).map_err(|_| {
            pyo3::exceptions::PyRuntimeError::new_err("native_archive_track_finish_failed")
        })
    }

    fn close(&mut self) -> PyResult<()> {
        self.writer.close().map_err(|_| {
            pyo3::exceptions::PyRuntimeError::new_err("native_archive_track_close_failed")
        })
    }
}

#[cfg(unix)]
#[pyfunction]
fn archive_track_writer(
    py: Python<'_>,
    stream: &Bound<'_, PyAny>,
    sample_rate: &Bound<'_, PyAny>,
) -> PyResult<NativeArchiveTrackWriter> {
    let rate = sample_rate.cast_exact::<PyInt>()
        .map_err(|_| invalid_request())?.extract::<u32>()
        .map_err(|_| invalid_request())?;
    let unavailable = || pyo3::exceptions::PyRuntimeError::new_err("native_archive_track_writer_unavailable");
    let file = duplicate_writable_archive_fileio(py, stream)?.ok_or_else(unavailable)?;
    let writer = archive_track_writer_impl::TrackWriter::new(file, rate)
        .map_err(|_| unavailable())?;
    Ok(NativeArchiveTrackWriter { writer })
}

/// Reservation effect inside the original caller's archive quota guard:
/// exact required extent and expected current size, not arbitrary growth.
#[cfg(unix)]
#[pyfunction]
fn archive_track_reserve(
    py: Python<'_>,
    stream: &Bound<'_, PyAny>,
    required: &Bound<'_, PyAny>,
    expected_current: &Bound<'_, PyAny>,
    target: &Bound<'_, PyAny>,
    sample_rate: &Bound<'_, PyAny>,
) -> PyResult<u64> {
    let count = |value: &Bound<'_, PyAny>| {
        value.cast_exact::<PyInt>().map_err(|_| invalid_request())?
            .extract::<u64>().map_err(|_| invalid_request())
    };
    let required = count(required)?;
    let expected_current = count(expected_current)?;
    let target = count(target)?;
    let rate = u32::try_from(count(sample_rate)?).map_err(|_| invalid_request())?;
    let unavailable = || pyo3::exceptions::PyRuntimeError::new_err("native_archive_reservation_unavailable");
    let file = duplicate_writable_archive_fileio(py, stream)?.ok_or_else(unavailable)?;
    archive_track_reservation::reserve(&file, required, expected_current, target, rate)
        .map_err(|_| unavailable())
}

/// Pure parse of the original host listener's already-observed readline.
/// The original callback retains peer admission and preparation authority.
#[pyfunction]
fn voice_incoming_caller(raw: &Bound<'_, PyBytes>) -> PyResult<String> {
    userio_core::decode_observed_incoming_caller(raw.as_bytes()).map_err(|error| {
        let message = match error {
            userio_core::VoiceIncomingFrameError::WrongAction =>
                "The incoming socket only prepares incoming calls",
            _ => "invalid incoming socket request",
        };
        PyValueError::new_err(message)
    })
}

/// Existing private configured caller only; unlike evaluate(), this specific
/// companion performs one fixed provider GET and does not accept a generic
/// command or URL from a public request.
#[pyfunction]
fn whatsapp_original_status<'py>(
    py: Python<'py>,
    base: &str,
    token: &str,
    timeout: f64,
    chat_id: &str,
    user_id: &str,
    account_ref: &str,
    attempt_id: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let timeout = std::time::Duration::try_from_secs_f64(timeout)
        .map_err(|_| pyo3::exceptions::PyRuntimeError::new_err("native_original_status_unavailable"))?;
    let result = py.detach(|| userio_provider_http::whatsapp_original_status::read_original_status(
        base, token, timeout, [chat_id, user_id, account_ref, attempt_id],
    )).map_err(|_| pyo3::exceptions::PyRuntimeError::new_err("native_original_status_unavailable"))?;
    to_python(py, result.unwrap_or(Value::Null))
}

/// Fixed original QR text send for the existing already-admitted caller.
#[pyfunction]
fn whatsapp_text_send(
    py: Python<'_>,
    base: &str,
    token: &str,
    timeout: f64,
    chat_id: &str,
    user_id: &str,
    account_ref: &str,
    attempt_id: &str,
    body: &str,
) -> PyResult<String> {
    let timeout = std::time::Duration::try_from_secs_f64(timeout)
        .map_err(|_| pyo3::exceptions::PyRuntimeError::new_err("native_whatsapp_send_unknown"))?;
    py.detach(|| {
        userio_provider_http::whatsapp_text_send::send_original_text(
            base,
            token,
            timeout,
            [chat_id, user_id, account_ref, attempt_id],
            body,
        )
    })
    .map_err(|_| pyo3::exceptions::PyRuntimeError::new_err("native_whatsapp_send_unknown"))
}

/// Fixed history request using the already-authorized personal VK client token.
#[pyfunction]
fn vk_history<'py>(
    py: Python<'py>,
    token: &str,
    peer_id: i64,
    count: u32,
    offset: u64,
) -> PyResult<Bound<'py, PyAny>> {
    use userio_provider_http::vk_history::{read_history, HistoryHttpError};
    let result = py
        .detach(|| read_history(token, peer_id, count, offset))
        .map_err(|error| match error {
            HistoryHttpError::Configuration => {
                pyo3::exceptions::PyValueError::new_err("VK history request is invalid")
            }
            HistoryHttpError::TooLarge => {
                pyo3::exceptions::PyValueError::new_err("слишком большой ответ VK")
            }
            HistoryHttpError::Transport => {
                pyo3::exceptions::PyRuntimeError::new_err("VK API временно недоступен")
            }
            HistoryHttpError::InvalidResponse => {
                pyo3::exceptions::PyRuntimeError::new_err("VK API вернул некорректный ответ")
            }
        })?;
    to_python(py, result)
}

/// Fixed source-bound QR reply for the existing approved connector caller.
#[pyfunction]
#[pyo3(signature=(base, token, timeout, account_ref, chat_id, message_id, thread_id,
                  expected_text, body, request_id, format=None))]
fn telegram_source_reply<'py>(
    py: Python<'py>,
    base: &str,
    token: &str,
    timeout: u64,
    account_ref: &str,
    chat_id: &str,
    message_id: &str,
    thread_id: &str,
    expected_text: &str,
    body: &str,
    request_id: &str,
    format: Option<&str>,
) -> PyResult<Bound<'py, PyAny>> {
    use userio_provider_http::telegram_source_reply::{send_source_reply, SourceReply};
    let result = py
        .detach(|| {
            send_source_reply(base, token, timeout, SourceReply {
                account_ref, chat_id, message_id, thread_id, expected_text,
                text: body, request_id, format,
            })
        })
        .map_err(|_| pyo3::exceptions::PyRuntimeError::new_err("native_telegram_reply_unknown"))?;
    to_python(py, result)
}

/// Fixed authoritative QR history reconciliation for an already-selected peer.
#[pyfunction]
fn telegram_reconcile<'py>(
    py: Python<'py>,
    base: &str,
    token: &str,
    account: &str,
    peer: &str,
    limit: u32,
    before_id: u32,
) -> PyResult<Bound<'py, PyAny>> {
    let value = py
        .detach(|| userio_provider_http::telegram_reconcile::reconcile(
            base, token, account, peer, limit, before_id,
        ))
        .map_err(|_| pyo3::exceptions::PyRuntimeError::new_err("native_telegram_reconcile_unavailable"))?;
    to_python(py, value)
}

/// Existing SMS gateway original-status GET: hashes only, never raw SMS body.
#[pyfunction]
fn sms_original_status<'py>(
    py: Python<'py>,
    base: &str,
    token: &str,
    recipient_hash: &str,
    body_hash: &str,
    key: &str,
    device_id: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let result = py
        .detach(|| {
            userio_provider_http::sms_original_status::read_original_status(
                base, token, recipient_hash, body_hash, key, device_id,
            )
        })
        .map_err(|_| pyo3::exceptions::PyRuntimeError::new_err("native_original_status_unavailable"))?;
    to_python(py, result.unwrap_or(Value::Null))
}

/// Existing SMS polling GET and scoped decode. The host retains its verified
/// local-timezone conversion for the raw provider ISO timestamps.
#[pyfunction]
fn sms_inbound<'py>(
    py: Python<'py>,
    base: &str,
    token: &str,
    device_id: &str,
) -> PyResult<Bound<'py, PyAny>> {
    use userio_core::sms_gateway_inbound::ExistingInboundScope;
    use userio_provider_http::sms_inbound::{ExistingSmsReadConfig, SmsInboundHttpClient};
    let unavailable = || pyo3::exceptions::PyRuntimeError::new_err("native_sms_inbound_unavailable");
    let rows = py
        .detach(|| {
            let scope = if device_id.is_empty() {
                ExistingInboundScope::GatewayAccount
            } else {
                ExistingInboundScope::Device(device_id.to_owned())
            };
            let mut client = SmsInboundHttpClient::from_existing_config(
                ExistingSmsReadConfig { url: base.to_owned(), token: token.to_owned() },
                scope,
            ).map_err(|_| ())?;
            client.read_candidates().map_err(|_| ())
        })
        .map_err(|_| unavailable())?;
    let messages = rows.into_iter().map(|row| serde_json::json!({
        "id":row.message_id,"from":row.sender,"body":row.body,
        "receivedAt":row.received_at_raw,"device_id":row.device_id
    })).collect();
    to_python(py, Value::Array(messages))
}

/// Existing gateway-account history GET, using the host's read position;
/// returns only an untrusted page, never a cursor write or sink receipt.
#[pyfunction]
fn sms_history<'py>(
    py: Python<'py>,
    base: &str,
    token: &str,
    after_id: u64,
    snapshot_id: u64,
    pending_ids: Vec<u64>,
) -> PyResult<Bound<'py, PyAny>> {
    use userio_core::{sms_gateway_inbound::ExistingInboundScope, sms_native_history::HistoryRequest};
    use userio_provider_http::sms_inbound::{ExistingSmsReadConfig, SmsInboundHttpClient};
    let value = py.detach(|| {
        let request = HistoryRequest::from_existing_position(after_id,snapshot_id,&pending_ids)
            .map_err(|_| ())?;
        let mut client = SmsInboundHttpClient::from_existing_config(
            ExistingSmsReadConfig {url:base.to_owned(),token:token.to_owned()},
            ExistingInboundScope::GatewayAccount,
        ).map_err(|_| ())?;
        client.read_native_history_json(&request).map_err(|_| ())
    }).map_err(|_| pyo3::exceptions::PyRuntimeError::new_err("native_sms_history_unavailable"))?;
    to_python(py, value)
}

/// Existing verified Matrix original-transaction history read, fixed GET
/// sequence only. No raw draft body or generic path in this companion.
#[pyfunction]
fn matrix_original_timeline<'py>(
    py: Python<'py>,
    base: &str,
    token: &str,
    room_id: &str,
    transaction_id: &str,
    pages: usize,
) -> PyResult<Bound<'py, PyAny>> {
    let value = py.detach(|| {
        userio_provider_http::matrix_original_timeline::read_original_timeline(
            base, token, room_id, transaction_id, pages,
        )
    }).map_err(|_| pyo3::exceptions::PyRuntimeError::new_err("native_matrix_original_timeline_unavailable"))?;
    to_python(py, value)
}

/// Existing configured Matrix sync read. Only selected joined timelines,
/// in provider order, are returned to the existing host poll worker.
#[pyfunction]
fn matrix_sync<'py>(
    py: Python<'py>,
    base: &str,
    token: &str,
    room_ids: Vec<String>,
    cursor: Option<String>,
) -> PyResult<Bound<'py, PyAny>> {
    use userio_provider_http::matrix_gap::{
        ExistingMatrixReadConfig, ExistingMatrixSyncScope, MatrixSyncHttpClient,
    };
    let receipt = py.detach(|| {
        let mut client = MatrixSyncHttpClient::from_existing_config(
            ExistingMatrixReadConfig {homeserver:base.to_owned(),token:token.to_owned()},
            ExistingMatrixSyncScope {room_ids,prior_sync:cursor},
        )?;
        client.read_host_timelines()
    }).map_err(|_| pyo3::exceptions::PyRuntimeError::new_err("native_matrix_sync_unavailable"))?;
    let timelines: Vec<Value> = receipt.timelines.into_iter().map(|row| serde_json::json!({
        "room_id":row.room_id,"limited":row.limited,"prev_batch":row.prev_batch,"events":row.events
    })).collect();
    to_python(py, serde_json::json!({"next_batch":receipt.next_batch,"timelines":timelines}))
}

/// Fixed selected Matrix sync receipt gap read; only the existing configured
/// account and room selection, no cursor commit or provider writes.
#[pyfunction]
#[pyo3(signature = (base, token, account_ref, room_ids, own_sender, include_own, room_id, start, stop, limit, prior_calls, remaining_seconds))]
fn matrix_gap<'py>(
    py: Python<'py>,
    base: &str,
    token: &str,
    account_ref: &str,
    room_ids: Vec<String>,
    own_sender: &str,
    include_own: bool,
    room_id: &str,
    start: Option<String>,
    stop: &str,
    limit: usize,
    prior_calls: usize,
    remaining_seconds: f64,
) -> PyResult<Bound<'py, PyAny>> {
    use userio_core::matrix_bound_gap::ExistingRoomGap;
    use userio_provider_http::matrix_gap::{read_host_gap, ExistingMatrixReadConfig};
    let value = py
        .detach(|| {
            read_host_gap(
                ExistingMatrixReadConfig {
                    homeserver: base.to_owned(),
                    token: token.to_owned(),
                },
                room_ids,
                ExistingRoomGap {
                    account_ref: account_ref.to_owned(),
                    room_id: room_id.to_owned(),
                    peer_id: room_id.to_owned(),
                    own_sender: own_sender.to_owned(),
                    include_own,
                    start,
                    prior_sync_bound: stop.to_owned(),
                    remaining_limit: limit,
                    timeline_slots: vec![],
                },
                prior_calls,
                remaining_seconds,
            )
        })
        .map_err(|_| pyo3::exceptions::PyRuntimeError::new_err("native_matrix_gap_unavailable"))?;
    to_python(py, value)
}

/// Fixed text send effect for the already-authorized stored Matrix connector.
#[pyfunction]
fn matrix_text_send<'py>(
    py: Python<'py>,
    base: &str,
    token: &str,
    room_id: &str,
    transaction_id: &str,
    body: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let value = py.detach(|| userio_provider_http::matrix_text_send::send_matrix_text(
        base, token, room_id, transaction_id, body,
    ));
    to_python(py, value)
}

/// Existing approved SMS draft's fixed gateway POST. All actual send
/// authority and the original stable key are retained by its caller.
#[pyfunction]
fn sms_text_send<'py>(
    py: Python<'py>,
    base: &str,
    token: &str,
    recipient: &str,
    body: &str,
    idempotency_key: &str,
    device_id: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let value = py.detach(|| userio_provider_http::sms_text_send::send_sms_text(
        base, token, recipient, body, idempotency_key, device_id,
    )).map_err(|_| pyo3::exceptions::PyRuntimeError::new_err("native_sms_send_unknown"))?;
    to_python(py, value)
}

fn speech_stt_error(error:userio_provider_http::voice_stt_http::SttHttpError)->PyErr {
    use userio_provider_http::voice_stt_http::SttHttpError;
    match error {
        SttHttpError::InvalidRoute|SttHttpError::InvalidRequest=>PyValueError::new_err("native STT route or request unavailable"),
        SttHttpError::Timeout=>pyo3::exceptions::PyTimeoutError::new_err("native STT transport timeout"),
        SttHttpError::Transport|SttHttpError::ConnectionReset|SttHttpError::ResponseLimit=>pyo3::exceptions::PyOSError::new_err("native STT transport failed"),
        SttHttpError::InvalidStream=>PyValueError::new_err("invalid transcription stream event"),
        SttHttpError::IncompleteStream=>PyValueError::new_err("incomplete transcription stream"),
        SttHttpError::InvalidAssetResponse=>PyValueError::new_err("invalid native TTS asset response"),
    }
}

/// Fixed direct non-streaming voice STT POST selected by existing BackendConfig.
#[pyfunction]
#[pyo3(signature=(url,key,model,language,boundary,wav,timeout,ca=None))]
fn speech_stt_http<'py>(
    py: Python<'py>,url:&str,key:&str,model:&str,language:&str,boundary:&str,
    wav:&Bound<'_,PyBytes>,timeout:f64,ca:Option<&Bound<'_,PyBytes>>,
)->PyResult<(u16,Bound<'py,PyBytes>)> {
    use userio_provider_http::voice_stt_http::post_stt_http;
    let audio=wav.as_bytes();
    let ca=ca.map(|value|value.as_bytes());
    let result=py.detach(||post_stt_http(url,key,model,language,boundary,audio,timeout,ca))
        .map_err(speech_stt_error)?;
    Ok((result.status,PyBytes::new(py,&result.body)))
}

#[pyclass]
struct NativeSttStream {
    stream:Option<userio_provider_http::voice_stt_http::TranscriptStream>,
}
#[pymethods]
impl NativeSttStream {
    fn next_event(&mut self,py:Python<'_>)->PyResult<Option<(String,String)>> {
        use userio_provider_http::voice_stt_http::TranscriptEvent;
        let Some(stream)=self.stream.as_mut() else { return Ok(None) };
        let event=py.detach(||stream.next_event()).map_err(speech_stt_error)?;
        Ok(event.map(|value|match value {
            TranscriptEvent::Delta(text)=>("transcript.text.delta".into(),text),
            TranscriptEvent::Done(text)=>("transcript.text.done".into(),text),
        }))
    }
    fn close(&mut self) {
        if let Some(mut stream)=self.stream.take() { stream.close(); }
    }
}

#[pyfunction]
#[pyo3(signature=(url,key,model,language,boundary,wav,timeout,ca=None))]
fn speech_stt_http_stream(
    py:Python<'_>,url:&str,key:&str,model:&str,language:&str,boundary:&str,
    wav:&Bound<'_,PyBytes>,timeout:f64,ca:Option<&Bound<'_,PyBytes>>,
)->PyResult<(u16,Option<Py<NativeSttStream>>)> {
    use userio_provider_http::voice_stt_http::open_stt_http_stream;
    let audio=wav.as_bytes();
    let ca=ca.map(|value|value.as_bytes());
    let response=py.detach(||open_stt_http_stream(url,key,model,language,boundary,audio,timeout,ca))
        .map_err(speech_stt_error)?;
    let stream=response.stream.map(|stream|Py::new(py,NativeSttStream{stream:Some(stream)})).transpose()?;
    Ok((response.status,stream))
}

fn speech_tts_error(error:userio_provider_http::voice_stt_http::SttHttpError)->PyErr {
    use userio_provider_http::voice_stt_http::SttHttpError;
    match error {
        SttHttpError::InvalidRoute|SttHttpError::InvalidRequest=>PyValueError::new_err("native TTS route or request unavailable"),
        SttHttpError::InvalidAssetResponse=>PyValueError::new_err("invalid native TTS asset response"),
        SttHttpError::Timeout=>pyo3::exceptions::PyTimeoutError::new_err("native TTS transport timeout"),
        _=>pyo3::exceptions::PyOSError::new_err("native TTS transport failed"),
    }
}

/// Existing direct warm TTS form POST; no account or credential lookup.
#[pyfunction]
#[pyo3(signature=(url,text,engine,timeout,ca=None))]
fn speech_warm_tts_http<'py>(
    py:Python<'py>,url:&str,text:&str,engine:&str,timeout:f64,ca:Option<&Bound<'_,PyBytes>>,
)->PyResult<(u16,Bound<'py,PyBytes>)> {
    use userio_provider_http::voice_tts_http::post_warm_tts_http;
    let ca=ca.map(|value|value.as_bytes());
    let response=py.detach(||post_warm_tts_http(url,text,engine,timeout,ca))
        .map_err(speech_tts_error)?;
    Ok((response.status,PyBytes::new(py,&response.body)))
}

/// Existing direct qwen-site POST and same-origin WAV GET with retained UID.
#[pyfunction]
#[pyo3(signature=(url,text,engine,uid,timeout,ca=None))]
fn speech_qwen_site_http<'py>(
    py:Python<'py>,url:&str,text:&str,engine:&str,uid:&str,timeout:f64,ca:Option<&Bound<'_,PyBytes>>,
)->PyResult<(u16,Bound<'py,PyBytes>)> {
    use userio_provider_http::voice_tts_http::post_qwen_site_http;
    let ca=ca.map(|value|value.as_bytes());
    let response=py.detach(||post_qwen_site_http(url,text,engine,uid,timeout,ca))
        .map_err(speech_tts_error)?;
    Ok((response.status,PyBytes::new(py,&response.body)))
}

/// Existing configured MiniMax one-shot JSON POST with retained bearer.
#[pyfunction]
#[pyo3(signature=(url,key,model,voice,text,timeout,ca=None))]
fn speech_minimax_tts_http<'py>(
    py:Python<'py>,url:&str,key:&str,model:&str,voice:&str,text:&str,timeout:f64,
    ca:Option<&Bound<'_,PyBytes>>,
)->PyResult<(u16,Bound<'py,PyBytes>)> {
    use userio_provider_http::voice_tts_http::post_minimax_tts_http;
    let ca=ca.map(|value|value.as_bytes());
    let response=py.detach(||post_minimax_tts_http(url,key,model,voice,text,timeout,ca))
        .map_err(speech_tts_error)?;
    Ok((response.status,PyBytes::new(py,&response.body)))
}

fn voice_llm_error(error:userio_provider_http::voice_stt_http::SttHttpError)->PyErr {
    use userio_provider_http::voice_stt_http::SttHttpError;
    match error {
        SttHttpError::InvalidRoute|SttHttpError::InvalidRequest=>PyValueError::new_err("native voice model route or request unavailable"),
        SttHttpError::Timeout=>pyo3::exceptions::PyTimeoutError::new_err("native voice model timeout"),
        SttHttpError::ConnectionReset=>pyo3::exceptions::PyConnectionResetError::new_err("native voice model connection reset"),
        _=>pyo3::exceptions::PyOSError::new_err("native voice model transport failed"),
    }
}

#[pyfunction]
#[pyo3(signature=(url,key,mode,model,history,max_tokens,effort,timeout,ca=None))]
fn voice_llm_reply_http<'py>(
    py:Python<'py>,url:&str,key:&str,mode:&str,model:&str,history:Vec<(String,String)>,
    max_tokens:i64,effort:&str,timeout:f64,ca:Option<&Bound<'_,PyBytes>>,
)->PyResult<(u16,Bound<'py,PyBytes>)> {
    use userio_provider_http::voice_llm_http::post_voice_reply_http;
    let ca=ca.map(|value|value.as_bytes());
    let response=py.detach(||post_voice_reply_http(url,key,mode,model,&history,max_tokens,effort,timeout,ca))
        .map_err(voice_llm_error)?;
    Ok((response.status,PyBytes::new(py,&response.body)))
}

#[pyfunction]
#[pyo3(signature=(url,model,timeout,ca=None))]
fn voice_llm_warm_http<'py>(
    py:Python<'py>,url:&str,model:&str,timeout:f64,ca:Option<&Bound<'_,PyBytes>>,
)->PyResult<(u16,Bound<'py,PyBytes>)> {
    use userio_provider_http::voice_llm_http::post_voice_warm_http;
    let ca=ca.map(|value|value.as_bytes());
    let response=py.detach(||post_voice_warm_http(url,model,timeout,ca)).map_err(voice_llm_error)?;
    Ok((response.status,PyBytes::new(py,&response.body)))
}

#[pyfunction]
#[pyo3(signature=(call,previous))]
fn voice_transcription_reserve<'py>(py:Python<'py>,call:&str,previous:Option<&Bound<'_,PyAny>>)
    ->PyResult<(bool,Bound<'py,PyAny>)> {
    let previous=previous.map(|value|from_python(value,0)).transpose()?;
    let (dispatch,job)=userio_core::reserve_voice_transcription(call,previous)
        .map_err(PyValueError::new_err)?;
    Ok((dispatch,to_python(py,job)?))
}

#[pyfunction]
fn voice_transcription_fail<'py>(py:Python<'py>,call:&str,current:&Bound<'_,PyAny>,attempt:u64,reason:&str)
    ->PyResult<Option<Bound<'py,PyAny>>> {
    userio_core::fail_voice_transcription(call,from_python(current,0)?,attempt,reason)
        .map(|job|to_python(py,job)).transpose()
}

#[pyfunction]
fn voice_transcription_complete<'py>(py:Python<'py>,call:&str,current:&Bound<'_,PyAny>,result:&Bound<'_,PyAny>)
    ->PyResult<Bound<'py,PyAny>> {
    let job=userio_core::complete_voice_transcription(call,from_python(current,0)?,&from_python(result,0)?)
        .map_err(PyValueError::new_err)?;
    to_python(py,job)
}

/// Existing consumed prepared-session policy; no independent authority.
#[pyfunction]
#[pyo3(signature=(mode,prepared,qa,host,matrix,provider,dot))]
fn voice_session_policy(mode:Option<&str>,prepared:bool,qa:bool,host:bool,matrix:bool,
    provider:bool,dot:bool)->userio_core::VoiceSessionPolicy {
    userio_core::voice_session_policy(mode,prepared,qa,host,matrix,provider,dot)
}

#[pyfunction]
fn voice_transport_frame(mode:&str,raw:&Bound<'_,PyBytes>)->PyResult<bool>{
    userio_core::validate_voice_transport_frame(mode,raw.as_bytes()).map_err(PyValueError::new_err)?;
    Ok(true)
}

#[pyfunction]
fn voice_matrix_crypto_response<'py>(py:Python<'py>,raw:&Bound<'_,PyBytes>,expected:&str)->PyResult<Bound<'py,PyAny>>{
    let response=userio_core::decode_matrix_crypto_response(raw.as_bytes(),expected)
        .map_err(pyo3::exceptions::PyRuntimeError::new_err)?;
    to_python(py,response)
}

#[pyfunction]
fn voice_command_queue_append<'py>(py:Python<'py>,jobs:&Bound<'_,PyAny>,job:&Bound<'_,PyAny>)->PyResult<Bound<'py,PyAny>>{
    let result=userio_core::append_voice_command(from_python(jobs,0)?,from_python(job,0)?)
        .map_err(PyValueError::new_err)?;
    to_python(py,result)
}
#[pyfunction]
fn voice_command_queue_complete<'py>(py:Python<'py>,jobs:&Bound<'_,PyAny>,job:&Bound<'_,PyAny>)->PyResult<Option<Bound<'py,PyAny>>>{
    userio_core::complete_voice_command(from_python(jobs,0)?,&from_python(job,0)?)
        .map_err(PyValueError::new_err)?.map(|value|to_python(py,value)).transpose()
}

#[pyfunction]
fn voice_phrase_cut(text:&str,first:bool,final_chunk:bool,protected:Vec<(usize,usize)>)->PyResult<i64>{
    userio_core::voice_phrase_cut(text,first,final_chunk,&protected).map_err(PyValueError::new_err)
}

/// Actual admitted private control line, no socket or caller authority.
#[pyfunction]
fn voice_control_request<'py>(py:Python<'py>,raw:&Bound<'_,PyBytes>)
    ->PyResult<(&'static str,Bound<'py,PyAny>)> {
    let (route,request)=userio_core::decode_control_request(raw.as_bytes())
        .map_err(|_|PyValueError::new_err("invalid voice control request"))?;
    Ok((route.as_str(),to_python(py,request)?))
}

#[pymodule]
fn _userio_core(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(evaluate, module)?)?;
    module.add_function(wrap_pyfunction!(archive_track_header, module)?)?;
    #[cfg(unix)]
    {
        module.add_class::<NativeArchiveTrackWriter>()?;
        module.add_function(wrap_pyfunction!(archive_track_writer, module)?)?;
        module.add_function(wrap_pyfunction!(archive_track_reserve, module)?)?;
        module.add_function(wrap_pyfunction!(archive_manifest_write, module)?)?;
        module.add_function(wrap_pyfunction!(archive_artifact_write, module)?)?;
        module.add_function(wrap_pyfunction!(voice_sdk_history_write, module)?)?;
        module.add_function(wrap_pyfunction!(voice_sdk_history_read, module)?)?;
    }
    module.add_function(wrap_pyfunction!(archive_recording_packets, module)?)?;
    module.add_function(wrap_pyfunction!(voice_incoming_caller, module)?)?;
    module.add_function(wrap_pyfunction!(voice_control_request, module)?)?;
    module.add_function(wrap_pyfunction!(voice_transport_frame, module)?)?;
    module.add_function(wrap_pyfunction!(voice_sdk_prompt, module)?)?;
    module.add_function(wrap_pyfunction!(voice_phrase_cut, module)?)?;
    module.add_function(wrap_pyfunction!(voice_secretary_call_readback, module)?)?;
    module.add_function(wrap_pyfunction!(voice_engine_plan, module)?)?;
    module.add_class::<NativeVoiceWorkerBootRoute>()?;
    module.add_function(wrap_pyfunction!(voice_worker_boot_route, module)?)?;
    module.add_class::<NativeVoiceQuestionUtterance>()?;
    module.add_function(wrap_pyfunction!(voice_question_utterance, module)?)?;
    module.add_function(wrap_pyfunction!(voice_question_admission, module)?)?;
    module.add_function(wrap_pyfunction!(voice_question_readback, module)?)?;
    module.add_function(wrap_pyfunction!(voice_question_receipt, module)?)?;
    module.add_class::<NativeVoiceQuestionCustody>()?;
    module.add_function(wrap_pyfunction!(voice_question_custody, module)?)?;
    module.add_function(wrap_pyfunction!(voice_terminal_plan, module)?)?;
    module.add_class::<NativeVoiceEventSubscribers>()?;
    module.add_function(wrap_pyfunction!(voice_event_subscribers, module)?)?;
    module.add_class::<NativeVoiceVadDetector>()?;
    module.add_function(wrap_pyfunction!(voice_vad_detector, module)?)?;
    module.add_function(wrap_pyfunction!(voice_recognition_quality, module)?)?;
    module.add_function(wrap_pyfunction!(voice_hangup_request, module)?)?;
    module.add_function(wrap_pyfunction!(voice_reasoning_mode, module)?)?;
    module.add_function(wrap_pyfunction!(voice_recognition_batch, module)?)?;
    module.add_class::<NativeVoiceTurnStreamState>()?;
    module.add_function(wrap_pyfunction!(voice_turn_stream_state, module)?)?;
    module.add_class::<NativeVoiceSpeechChunkBudget>()?;
    module.add_function(wrap_pyfunction!(voice_speech_chunk_budget, module)?)?;
    module.add_class::<NativeVoiceSdkTurnLifecycle>()?;
    module.add_function(wrap_pyfunction!(voice_sdk_turn_lifecycle, module)?)?;
    module.add_class::<NativeTelegramConnectorRpc>()?;
    module.add_function(wrap_pyfunction!(telegram_connector_rpc, module)?)?;
    module.add_function(wrap_pyfunction!(voice_matrix_crypto_response, module)?)?;
    module.add_function(wrap_pyfunction!(voice_command_queue_append, module)?)?;
    module.add_function(wrap_pyfunction!(voice_command_queue_complete, module)?)?;
    module.add_function(wrap_pyfunction!(voice_session_policy, module)?)?;
    module.add_function(wrap_pyfunction!(voice_recognized_segments, module)?)?;
    module.add_class::<NativeVoiceTranscriptionCursor>()?;
    module.add_function(wrap_pyfunction!(voice_transcription_cursor, module)?)?;
    module.add_function(wrap_pyfunction!(voice_digital_silence, module)?)?;
    module.add_function(wrap_pyfunction!(voice_transcription_reserve, module)?)?;
    module.add_function(wrap_pyfunction!(voice_transcription_fail, module)?)?;
    module.add_function(wrap_pyfunction!(voice_transcription_complete, module)?)?;
    module.add_class::<NativeVoiceRecordingClose>()?;
    module.add_function(wrap_pyfunction!(voice_recording_close, module)?)?;
    module.add_class::<NativeVoiceTurnPlaybackGate>()?;
    module.add_function(wrap_pyfunction!(voice_turn_playback_gate, module)?)?;
    module.add_class::<NativeVoiceGatewayLifecycle>()?;
    module.add_function(wrap_pyfunction!(voice_gateway_lifecycle, module)?)?;
    module.add_function(wrap_pyfunction!(speech_warm_tts_http, module)?)?;
    module.add_function(wrap_pyfunction!(speech_qwen_site_http, module)?)?;
    module.add_function(wrap_pyfunction!(speech_minimax_tts_http, module)?)?;
    module.add_function(wrap_pyfunction!(voice_llm_reply_http, module)?)?;
    module.add_function(wrap_pyfunction!(voice_llm_warm_http, module)?)?;
    module.add_function(wrap_pyfunction!(speech_stt_http, module)?)?;
    module.add_class::<NativeSttStream>()?;
    module.add_function(wrap_pyfunction!(speech_stt_http_stream, module)?)?;
    module.add_class::<NativeRecognitionState>()?;
    module.add_function(wrap_pyfunction!(voice_recognition_state, module)?)?;
    module.add_class::<NativeIncomingMedia>()?;
    module.add_function(wrap_pyfunction!(voice_incoming_media, module)?)?;
    module.add_class::<NativePlaybackPacketizer>()?;
    module.add_function(wrap_pyfunction!(voice_playback_packetizer, module)?)?;
    module.add_class::<NativeFixedSpeechCache>()?;
    module.add_function(wrap_pyfunction!(voice_fixed_speech_cache, module)?)?;
    module.add_function(wrap_pyfunction!(speech_wait_manifest, module)?)?;
    module.add_class::<NativeVoicePreparedRegistry>()?;
    module.add_function(wrap_pyfunction!(voice_prepared_registry, module)?)?;
    module.add_function(wrap_pyfunction!(speech_wav_decode, module)?)?;
    module.add_function(wrap_pyfunction!(speech_pcm_quality, module)?)?;
    module.add_function(wrap_pyfunction!(speech_pcm_resample, module)?)?;
    module.add_function(wrap_pyfunction!(whatsapp_original_status, module)?)?;
    module.add_function(wrap_pyfunction!(whatsapp_text_send, module)?)?;
    module.add_function(wrap_pyfunction!(vk_history, module)?)?;
    module.add_function(wrap_pyfunction!(telegram_source_reply, module)?)?;
    module.add_function(wrap_pyfunction!(telegram_reconcile, module)?)?;
    module.add_function(wrap_pyfunction!(sms_original_status, module)?)?;
    module.add_function(wrap_pyfunction!(sms_inbound, module)?)?;
    module.add_function(wrap_pyfunction!(sms_history, module)?)?;
    module.add_function(wrap_pyfunction!(matrix_original_timeline, module)?)?;
    module.add_function(wrap_pyfunction!(matrix_sync, module)?)?;
    module.add_function(wrap_pyfunction!(matrix_gap, module)?)?;
    module.add_function(wrap_pyfunction!(matrix_text_send, module)?)?;
    module.add_function(wrap_pyfunction!(sms_text_send, module)?)?;
    module.add_function(wrap_pyfunction!(evaluate_batch, module)?)?;
    module.add_function(wrap_pyfunction!(evaluate_contact, module)?)?;
    module.add_function(wrap_pyfunction!(evaluate_message_pairs, module)?)?;
    Ok(())
}
