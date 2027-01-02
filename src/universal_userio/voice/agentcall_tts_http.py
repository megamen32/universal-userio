"""Selected direct warm TTS transport; existing provider selection owns the route."""
import urllib.error
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_speech_warm_tts_http_for,
    native_speech_qwen_site_http_for, native_speech_minimax_tts_http_for,
)
from universal_userio.voice.agentcall_voice_http import (
    selected_voice_http_ca, bind_voice_http_ca, checked_voice_http_response, check_voice_http_status,
)


def _selected_tts_http(url,companion):
    evaluate=configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback supports original HTTPS/proxy
        return None
    ca=selected_voice_http_ca(url,"native TTS")
    post=companion(evaluate)
    if post is None:
        raise CoreBindingError()
    return bind_voice_http_ca(post,ca)


def selected_warm_tts_http(url):
    return _selected_tts_http(url,native_speech_warm_tts_http_for)


def selected_qwen_site_http(url):
    return _selected_tts_http(url,native_speech_qwen_site_http_for)


def selected_minimax_tts_http(url):
    return _selected_tts_http(url,native_speech_minimax_tts_http_for)


def _submit_tts_http(post,url,args):
    try:
        result=post(url,*args)
    except TimeoutError:
        raise
    except OSError:
        raise urllib.error.URLError("native TTS transport failed") from None
    status,body=checked_voice_http_response(result)
    if type(body) is not bytes:
        raise CoreBindingError()
    check_voice_http_status(status,url,"native TTS")
    return body


def submit_warm_tts_http(post,url,text,engine,timeout):
    # Legacy qwen-warm/Silero have no bearer, UID or separate credential.
    return _submit_tts_http(post,url,(text,engine,timeout))


def submit_qwen_site_http(post,url,text,engine,uid,timeout):
    # Preserve the configured UID and exact provider selection.
    return _submit_tts_http(post,url,(text,engine,uid,timeout))


def submit_minimax_tts_http(post,url,key,model,voice,text,timeout):
    return _submit_tts_http(post,url,(key,model,voice,text,timeout))
