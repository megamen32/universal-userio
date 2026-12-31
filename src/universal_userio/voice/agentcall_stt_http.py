"""Selected direct nonstreaming STT transport; no new authority or credential source."""
import urllib.error
import urllib.parse
import urllib.request
import uuid
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_speech_stt_http_for,
)


def selected_stt_http(config):
    evaluate=configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback supports original HTTPS/proxy/SSE
        return None
    url=urllib.parse.urlsplit(config.stt_url)
    # urllib's existing environment proxy decision is the route authority.
    # A configured non-bypassed proxy, HTTPS trust or SSE is not ported yet.
    proxies=urllib.request.getproxies()
    if (config.stt_stream or url.scheme!="http" or not url.hostname or url.username is not None
            or url.fragment or (proxies.get("http") and not urllib.request.proxy_bypass(url.netloc))):
        raise ValueError("native STT route unavailable: direct nonstream HTTP required")
    post=native_speech_stt_http_for(evaluate)
    if post is None:
        raise CoreBindingError()
    return post


def submit_stt_http(post,config,wav):
    boundary=f"agentcall-{uuid.uuid4().hex}"
    try:
        result=post(config.stt_url,config.stt_api_key,config.stt_model,config.language,boundary,
                    wav,config.request_timeout)
    except TimeoutError:
        raise
    except OSError:
        raise urllib.error.URLError("native STT transport failed") from None
    if (type(result) is not tuple or len(result)!=2 or type(result[0]) is not int
            or not 100<=result[0]<=599 or type(result[1]) is not bytes):
        raise CoreBindingError()
    status,body=result
    if not 200<=status<300:
        raise urllib.error.HTTPError(config.stt_url,status,"native STT HTTP refusal",None,None)
    return body
