"""Selected direct qwen-warm transport; existing provider selection owns the route."""
import urllib.error
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_speech_qwen_warm_http_for,
)
from universal_userio.voice.agentcall_voice_http import (
    require_direct_voice_http, checked_voice_http_response, check_voice_http_status,
)


def selected_qwen_warm_http(config):
    evaluate=configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback supports original HTTPS/proxy
        return None
    require_direct_voice_http(config.tts_url,"native TTS")
    post=native_speech_qwen_warm_http_for(evaluate)
    if post is None:
        raise CoreBindingError()
    return post


def submit_qwen_warm_http(post,config,text):
    try:
        # Legacy qwen-warm has no bearer, UID or separate provider credential.
        result=post(config.tts_url,text,config.tts_engine,config.request_timeout)
    except TimeoutError:
        raise
    except OSError:
        raise urllib.error.URLError("native TTS transport failed") from None
    status,wav=checked_voice_http_response(result)
    if type(wav) is not bytes:
        raise CoreBindingError()
    check_voice_http_status(status,config.tts_url,"native TTS")
    return wav
