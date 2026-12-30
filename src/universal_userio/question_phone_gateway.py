"""Production adapter for the question call port: the one AgentCall gateway.

``GatewayAdapter.originate(spec)`` opens the gateway's existing control socket
and asks for one ``question_call`` with the exclusive ``not_after``; the
gateway refuses a late one itself. Every socket wait is bounded; a lost or
silent connection raises, which the route records as unknown and never
dials again. ``ready()`` asks the gateway whether it can really place the
call, play prompts and hear DTMF and speech now. Off by default.
"""
from __future__ import annotations

import json
import os
import socket
import threading

GATEWAY_PROTOCOL = 'agentcall.question.v1'
DEFAULT_SOCKET = '/run/agentcall/control.sock'
MAX_LINE = 65536


def _connect(path: str, timeout: float) -> socket.socket:
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.settimeout(timeout)
    try:
        sock.connect(path)
    except BaseException:
        sock.close()
        raise
    return sock


def _send(sock: socket.socket, message: dict) -> None:
    sock.sendall((json.dumps(message, ensure_ascii=False) + '\n').encode())


def _receive(stream, sock: socket.socket, timeout: float) -> dict:
    sock.settimeout(timeout)
    line = stream.readline(MAX_LINE)
    if not line.endswith(b'\n'):
        raise ConnectionError('gateway connection lost')
    reply = json.loads(line)
    if not isinstance(reply, dict):
        raise ValueError('gateway reply is not an object')
    return reply


def capable(reply: dict) -> bool:
    return (reply.get('protocol') == GATEWAY_PROTOCOL and reply.get('question_call') is True
            and reply.get('not_after') is True and reply.get('say') is True
            and set(reply.get('listen') or ()) >= {'dtmf', 'speech'})


def listen_event(reply: dict) -> dict:
    """Gateway reply -> dialogue event; anything unexpected raises."""
    event = reply.get('event')
    if event == 'input' and reply.get('method') in {'dtmf', 'speech'} and isinstance(reply.get('value'), str):
        return {'kind': 'input', 'method': reply['method'], 'value': reply['value']}
    if event in {'silence', 'hangup'}:
        return {'kind': event}
    raise RuntimeError('gateway listen failed')


class GatewayCall:
    """An answered call: bounded say / listen / hangup over one connection."""

    def __init__(self, sock, stream, step_seconds: float):
        self.sock, self.stream, self.step_seconds = sock, stream, step_seconds

    def _step(self, message: dict) -> dict:
        _send(self.sock, message)
        return _receive(self.stream, self.sock, self.step_seconds)

    def say(self, text: str) -> None:
        if self._step({'op': 'say', 'text': text}).get('event') not in {'said', 'hangup'}:
            raise RuntimeError('gateway speech output failed')

    def listen(self) -> dict:
        return listen_event(self._step({'op': 'listen'}))

    def hangup(self) -> None:
        try:
            self._step({'op': 'hangup'})
        except (OSError, ValueError):
            pass
        finally:
            self.stream.close()
            self.sock.close()


class GatewayAdapter:
    def __init__(self, socket_path: str = DEFAULT_SOCKET, *, originate_seconds: float = 240.0,
                 step_seconds: float = 60.0, probe_seconds: float = 15.0):
        self.socket_path, self.originate_seconds = socket_path, originate_seconds
        self.step_seconds, self.probe_seconds = step_seconds, probe_seconds

    def ready(self) -> bool:
        try:
            with _connect(self.socket_path, self.probe_seconds) as sock, sock.makefile('rb') as stream:
                _send(sock, {'action': 'question_call_probe', 'protocol': GATEWAY_PROTOCOL})
                return capable(_receive(stream, sock, self.probe_seconds))
        except (OSError, ValueError):
            return False

    def originate(self, spec: dict) -> dict:
        sock = _connect(self.socket_path, self.probe_seconds)
        stream = sock.makefile('rb')
        try:
            _send(sock, {'action': 'question_call', 'protocol': GATEWAY_PROTOCOL,
                         **{key: spec.get(key) for key in
                            ('call_id', 'request_id', 'attempt_id', 'target_ref', 'not_after')}})
            reply = _receive(stream, sock, self.originate_seconds)
        except BaseException:
            stream.close()
            sock.close()
            raise
        if reply.get('event') == 'answered':
            return {'outcome': 'answered', 'handle': GatewayCall(sock, stream, self.step_seconds)}
        stream.close()
        sock.close()
        outcome = reply.get('event')
        return {'outcome': outcome if outcome in {'no_answer', 'refused'} else 'unknown'}


def drain_at_start(route) -> None:
    """Dial attempts that waited while nothing ran; a found dialling stays unknown."""
    route.drain()


def install(service, env=os.environ):
    """Wire the gateway adapter when the question route is enabled; drain once."""
    from .question_call_core import config_from_env
    from .question_phone_route import route_for
    from .question_call_core import config_ready
    config = config_from_env(env)
    if not config.enabled:
        return None
    if not config_ready(config):
        # Incomplete configuration: close what cannot be dialled any more, dial nothing.
        route = route_for(service, env)
        threading.Thread(target=route.close_unservable, name='question-phone-start', daemon=True).start()
        return None
    adapter = GatewayAdapter(str(env.get('USERIO_QUESTION_PHONE_GATEWAY_SOCKET') or DEFAULT_SOCKET))
    service._question_phone_adapter = adapter
    route = route_for(service, env)
    threading.Thread(target=drain_at_start, args=(route,), name='question-phone-start', daemon=True).start()
    return adapter
