"""Selected direct warm TTS transport; existing provider selection owns the route."""
import urllib.error
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_speech_warm_tts_http_for,
)
from universal_userio.voice.agentcall_voice_http import (
    require_direct_voice_http, checked_voice_http_response, check_voice_http_status,
)


def selected_warm_tts_http(url):
    evaluate=configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback supports original HTTPS/proxy
        return None
    require_direct_voice_http(url,"native TTS")
    post=native_speech_warm_tts_http_for(evaluate)
    if post is None:
        raise CoreBindingError()
    return post


def submit_warm_tts_http(post,url,text,engine,timeout):
    try:
        # Legacy qwen-warm/Silero have no bearer, UID or separate provider credential.
        result=post(url,text,engine,timeout)
    except TimeoutError:
        raise
    except OSError:
        raise urllib.error.URLError("native TTS transport failed") from None
    status,wav=checked_voice_http_response(result)
    if type(wav) is not bytes:
        raise CoreBindingError()
    check_voice_http_status(status,url,"native TTS")
    return wav
