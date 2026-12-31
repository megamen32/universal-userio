"""Selected direct STT transport; no new authority or credential source."""
import urllib.error
import urllib.parse
import urllib.request
import uuid
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_speech_stt_http_for,
    native_speech_stt_http_stream_for,
)


def selected_stt_http(config):
    evaluate=configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback supports original HTTPS/proxy/SSE
        return None
    url=urllib.parse.urlsplit(config.stt_url)
    # urllib's existing environment proxy decision is the route authority.
    # A configured non-bypassed proxy or HTTPS trust is not ported yet.
    proxies=urllib.request.getproxies()
    if (url.scheme!="http" or not url.hostname or url.username is not None
            or url.fragment or (proxies.get("http") and not urllib.request.proxy_bypass(url.netloc))):
        raise ValueError("native STT route unavailable: direct HTTP required")
    post=(native_speech_stt_http_stream_for(evaluate) if config.stt_stream
          else native_speech_stt_http_for(evaluate))
    if post is None:
        raise CoreBindingError()
    return post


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


def _checked_response(result):
    if (type(result) is not tuple or len(result)!=2 or type(result[0]) is not int
            or not 100<=result[0]<=599):
        raise CoreBindingError()
    return result


def _check_status(status,config):
    if not 200<=status<300:
        raise urllib.error.HTTPError(config.stt_url,status,"native STT HTTP refusal",None,None)


def submit_stt_http(post,config,wav):
    status,body=_checked_response(_submit(post,config,wav))
    if type(body) is not bytes:
        raise CoreBindingError()
    _check_status(status,config)
    return body


def submit_stt_stream(post,config,wav,on_delta=None):
    result=_submit(post,config,wav)
    stream=result[1] if type(result) is tuple and len(result)==2 else None
    close=getattr(stream,"close",None)
    try:
        status,stream=_checked_response(result)
        _check_status(status,config)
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
