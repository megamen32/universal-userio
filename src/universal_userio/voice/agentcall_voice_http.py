"""Shared direct voice HTTP selection; no transport or credential authority."""
import urllib.error
import urllib.parse
import urllib.request
from universal_userio.rust_core_binding import CoreBindingError


def require_direct_voice_http(raw_url,label):
    url=urllib.parse.urlsplit(raw_url)
    # urllib's existing environment proxy decision is the route authority.
    # A configured non-bypassed proxy or HTTPS trust is not ported yet.
    proxies=urllib.request.getproxies()
    if (url.scheme!="http" or not url.hostname or url.username is not None
            or url.fragment or (proxies.get("http") and not urllib.request.proxy_bypass(url.netloc))):
        raise ValueError(f"{label} route unavailable: direct HTTP required")


def checked_voice_http_response(result):
    if (type(result) is not tuple or len(result)!=2 or type(result[0]) is not int
            or not 100<=result[0]<=599):
        raise CoreBindingError()
    return result


def check_voice_http_status(status,url,label):
    if not 200<=status<300:
        raise urllib.error.HTTPError(url,status,f"{label} HTTP refusal",None,None)
