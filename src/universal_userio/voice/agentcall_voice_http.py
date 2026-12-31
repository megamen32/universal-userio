"""Shared direct voice HTTP selection; no transport or credential authority."""
import urllib.error
import urllib.parse
import urllib.request
from universal_userio.rust_core_binding import CoreBindingError


def selected_voice_http_ca(raw_url,label):
    url=urllib.parse.urlsplit(raw_url)
    # Preserve the existing urllib proxy routing decision for each scheme.
    proxies=urllib.request.getproxies()
    if (url.scheme not in ("http","https") or not url.hostname or url.username is not None
            or url.fragment or (proxies.get(url.scheme) and not urllib.request.proxy_bypass(url.netloc))):
        raise ValueError(f"{label} route unavailable: direct HTTP or proven HTTPS required")
    if url.scheme=="http":
        return None
    from universal_userio.voice.agentcall_voice_tls import existing_https_ca
    try:
        return existing_https_ca()
    except Exception:
        # Never leak CA paths, contents or OpenSSL errors in provider logs.
        raise ValueError(f"{label} route unavailable: protected file-only HTTPS trust required") from None


def bind_voice_http_ca(post,ca):
    if ca is None:
        return post
    return lambda *args:post(*args,ca)


def checked_voice_http_response(result):
    if (type(result) is not tuple or len(result)!=2 or type(result[0]) is not int
            or not 100<=result[0]<=599):
        raise CoreBindingError()
    return result


def check_voice_http_status(status,url,label):
    if not 200<=status<300:
        raise urllib.error.HTTPError(url,status,f"{label} HTTP refusal",None,None)
