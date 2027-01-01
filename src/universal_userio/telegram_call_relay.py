"""Private call-only binding to the existing owner of one Telegram session."""
from http.client import HTTPException
import json
import os
from pathlib import Path
import stat
from urllib.parse import urlsplit
from urllib.request import build_opener, HTTPRedirectHandler, ProxyHandler, Request

PREFIX = '/userio/telegram/calls/'
DEFAULT_CONTROL_SOCKET = '/run/agentcall/control.sock'
METHODS = frozenset({
    'messages.getDhConfig', 'phone.requestCall', 'phone.confirmCall',
    'phone.sendSignalingData', 'phone.discardCall',
})


class _NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


class TelegramCallRelay:
    def __init__(self, *, account_ref, target, authorized_user, base_url, token_file, control_socket):
        url = urlsplit(base_url)
        if (not url.hostname or url.username is not None or url.query or url.fragment
                or url.path not in ('', '/') or url.port == 0
                or not (url.scheme == 'https' or url.scheme == 'http'
                        and url.hostname in {'127.0.0.1', '::1'})):
            raise ValueError('private Telegram call relay origin required')
        if not Path(token_file).is_absolute() or not Path(control_socket).is_absolute():
            raise ValueError('absolute Telegram call relay paths required')
        self.account_ref, self.target, self.authorized_user = account_ref, target, authorized_user
        self.base_url, self.token_file, self.control_socket = base_url.rstrip('/'), token_file, control_socket
        self.opener = build_opener(ProxyHandler({}), _NoRedirect()).open

    def _token(self):
        fd = os.open(self.token_file, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
        with os.fdopen(fd, 'rb') as stream:
            meta = os.fstat(stream.fileno())
            if (not stat.S_ISREG(meta.st_mode) or meta.st_uid not in {0, os.geteuid()}
                    or meta.st_mode & 0o077 or meta.st_size > 4096):
                raise ValueError('private call relay credential required')
            data = stream.read(4097).strip()
            if not data or len(data) > 4096 or any(x < 33 or x > 126 for x in data):
                raise ValueError('invalid call relay credential')
            return data.decode('ascii')

    def _request(self, method, path, payload=None):
        request = Request(self.base_url + path, method=method,
                          headers={'Authorization': 'Bearer ' + self._token(),
                                   'Content-Type': 'application/json'},
                          data=None if payload is None else json.dumps(payload).encode())
        with self.opener(request, timeout=10) as response:
            data = response.read(1_048_577)
        if len(data) > 1_048_576:
            raise ValueError('call relay response too large')
        value = json.loads(data)
        if not isinstance(value, dict) or value.get('ok') is False or value.get('error'):
            raise ValueError('call relay refused request')
        return value

    def verify(self, target):
        """Only a fresh, exact capability read can qualify a new local claim."""
        if target != self.target:
            raise PermissionError('Telegram call relay recipient is not authorized')
        if not Path(self.control_socket).is_socket():
            raise PermissionError('Telegram voice control socket unavailable')
        try:
            caps = self._request('GET', PREFIX + 'capabilities')
            methods = caps.get('methods')
            if (caps.get('configured') is not True or caps.get('account_id') != self.account_ref
                    or caps.get('recipient_id') != target or not isinstance(methods, list)
                    or not all(isinstance(method, str) for method in methods)
                    or not METHODS.issubset(methods)):
                raise ValueError('capabilities do not match call route')
        except (OSError, ValueError, HTTPException):
            raise PermissionError('account-bound Telegram call relay is not ready') from None
