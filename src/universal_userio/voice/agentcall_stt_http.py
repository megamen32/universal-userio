"""Selected direct STT transport; no new authority or credential source."""
import urllib.error
import uuid
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_speech_stt_http_for,
    native_speech_stt_http_stream_for,
)
from universal_userio.voice.agentcall_voice_http import (
    selected_voice_http_ca, bind_voice_http_ca, checked_voice_http_response, check_voice_http_status,
)


def selected_stt_http(config):
    evaluate=configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback supports original HTTPS/proxy/SSE
        return None
    ca=selected_voice_http_ca(config.stt_url,"native STT")
    post=(native_speech_stt_http_stream_for(evaluate) if config.stt_stream
          else native_speech_stt_http_for(evaluate))
    if post is None:
        raise CoreBindingError()
    return bind_voice_http_ca(post,ca)


def _submit(post,config,wav):
    boundary=f"agentcall-{uuid.uuid4().hex}"
    try:
        result=post(config.stt_url,config.stt_api_key,config.stt_model,config.language,boundary,
                    wav,config.request_timeout)
    except TimeoutError:
        raise
    except OSError:
        raise urllib.error.URLError("native STT transport failed") from None
    return result


def submit_stt_http(post,config,wav):
    status,body=checked_voice_http_response(_submit(post,config,wav))
    if type(body) is not bytes:
        raise CoreBindingError()
    check_voice_http_status(status,config.stt_url,"native STT")
    return body


def submit_stt_stream(post,config,wav,on_delta=None):
    result=_submit(post,config,wav)
    stream=result[1] if type(result) is tuple and len(result)==2 else None
    close=getattr(stream,"close",None)
    try:
        status,stream=checked_voice_http_response(result)
        check_voice_http_status(status,config.stt_url,"native STT")
        read=getattr(stream,"next_event",None)
        if not callable(read) or not callable(close):
            raise CoreBindingError()
        while True:
            try:
                event=read()
            except TimeoutError:
                raise
            except OSError:
                raise urllib.error.URLError("native STT stream failed") from None
            if event is None:
                raise ValueError("incomplete transcription stream")
            if (type(event) is not tuple or len(event)!=2
                    or type(event[0]) is not str or type(event[1]) is not str):
                raise CoreBindingError()
            kind,text=event
            if kind=="transcript.text.done":
                return text.strip()
            if kind!="transcript.text.delta":
                raise ValueError("invalid transcription stream event")
            if on_delta:
                on_delta(text)
    finally:
        if callable(close):
            close()
