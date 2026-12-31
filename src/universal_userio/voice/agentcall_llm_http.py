"""Selected raw voice provider effects; the existing host owns routing/history."""
import urllib.error
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,
    native_voice_llm_reply_http_for,native_voice_llm_warm_http_for,
)
from universal_userio.voice.agentcall_voice_http import (
    selected_voice_http_ca,bind_voice_http_ca,checked_voice_http_response,check_voice_http_status,
)


def _selected_llm_http(url,companion):
    evaluate=configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback
        return None
    ca=selected_voice_http_ca(url,"native voice model")
    post=companion(evaluate)
    if post is None:
        raise CoreBindingError()
    return bind_voice_http_ca(post,ca)


def selected_voice_reply_http(url):
    return _selected_llm_http(url,native_voice_llm_reply_http_for)


def selected_voice_warm_http(url):
    return _selected_llm_http(url,native_voice_llm_warm_http_for)


def retained_voice_history(history):
    # The actual LocalSpeechPipeline producers use exactly role/content.
    # Snapshot before a cancellable/provider attempt; never invent tools.
    if any(type(row) is not dict or set(row)!={"role","content"}
           or not isinstance(row["role"],str) or not isinstance(row["content"],str) for row in history):
        raise CoreBindingError()
    return [(str(row["role"]),str(row["content"])) for row in history]


def _submit(post,url,args):
    try:
        result=post(url,*args)
    except (TimeoutError,ConnectionResetError):
        # Only a native proven response-body OS reset reaches the existing retry.
        raise
    except OSError:
        raise urllib.error.URLError("native voice model transport failed") from None
    status,body=checked_voice_http_response(result)
    if type(body) is not bytes:
        raise CoreBindingError()
    check_voice_http_status(status,url,"native voice model")
    return body


def submit_voice_reply_http(post,url,key,mode,model,history,max_tokens,effort,timeout):
    return _submit(post,url,(key,mode,model,history,max_tokens,effort,timeout))


def submit_voice_warm_http(post,url,model,timeout):
    return _submit(post,url,(model,timeout))
