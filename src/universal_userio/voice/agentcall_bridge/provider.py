"""Shared model routing, availability and worker environment."""

from __future__ import annotations

from pathlib import Path
import concurrent.futures
import hashlib
import json
import math
import os
import re
import stat
import threading
import time
import urllib.error
import urllib.request

from .config import BackendConfig
from .events import _log


# Availability only; never share phone prompts, targets or tool receipts.
PRIMARY_PROVIDER_CACHE: dict[tuple[str, str, str], tuple[float, bool]] = {}
PRIMARY_PROVIDER_PROBE_LOCK = threading.Lock()

def clean_fast_agent_answer(stdout: str) -> str:
    answer = re.sub(r"\x1b\[[0-9;?]*[ -/]*[@-~]", "", stdout)
    answer = re.sub(r"<think>.*?</think>\s*", "", answer, flags=re.DOTALL)
    answer = answer.strip()
    if not answer:
        raise RuntimeError("Fast Agent returned an empty answer")
    return answer[:1200]


class VoiceModelRefused(RuntimeError):
    """Definite model-provider rejection, never a tool or TTS replay signal."""
    def __init__(self,status):
        self.status=status
        super().__init__(f'model provider refused HTTP status {status}')


class VoiceProviderRouter:
    """Shared provider admission/auth only; no conversation or tool state."""

    def __init__(self, config: BackendConfig):
        self.config = config

    def _primary_cache_key(self) -> tuple[str, str, str]:
        return (self.config.fast_agent_base_url, self.config.fast_agent_primary_probe_model,
                hashlib.sha256(self.config.llm_api_key.encode()).hexdigest())

    def _mark_primary_unavailable(self) -> None:
        with PRIMARY_PROVIDER_PROBE_LOCK:
            PRIMARY_PROVIDER_CACHE[self._primary_cache_key()] = (
                time.monotonic() + self.config.fast_agent_provider_backoff, False)

    def _probe_primary(self) -> bool:
        """Read MiniMax's quota metadata; never pay for a test completion."""
        key = self._primary_cache_key()
        with PRIMARY_PROVIDER_PROBE_LOCK:
            now = time.monotonic()
            cached = PRIMARY_PROVIDER_CACHE.get(key)
            if cached and cached[0] > now:
                return cached[1]
            request = urllib.request.Request(
                'https://www.minimax.io/v1/token_plan/remains',
                headers={"Authorization": "Bearer " + self.config.llm_api_key},
            )
            available = True
            reset_seconds = self.config.fast_agent_provider_backoff
            try:
                with urllib.request.urlopen(request, timeout=self.config.fast_agent_probe_timeout) as response:
                    raw = response.read(65537)
                if len(raw) > 65536:
                    raise ValueError('oversized quota response')
                data = json.loads(raw)
                if data.get('base_resp', {}).get('status_code') != 0:
                    raise ValueError('quota request not accepted')
                row = next(item for item in data['model_remains'] if item.get('model_name') == 'general')
                for prefix in ('current_interval', 'current_weekly'):
                    status_value = row[prefix + '_status']
                    percent = row[prefix + '_remaining_percent']
                    if (type(status_value) is not int or status_value not in (1, 2)
                            or type(percent) not in (int, float) or not 0 <= percent <= 100):
                        raise ValueError('unknown quota status')
                available = not any(row[p+'_status'] == 2 and row[p+'_remaining_percent'] == 0
                                    for p in ('current_interval', 'current_weekly'))
                if not available and row['current_interval_status'] == 2:
                    end = row.get('end_time')
                    if type(end) in (int, float) and math.isfinite(end):
                        reset_seconds = max(1, end / 1000 - time.time())
            except urllib.error.HTTPError as error:
                available = error.code not in {429, 500, 502, 503, 504, 529}
                error.close()
            except (OSError, ValueError, TypeError, KeyError, AttributeError, StopIteration):
                # No provider rejection proved; do not log request/auth objects.
                pass
            ttl = 15 if available else min(self.config.fast_agent_provider_backoff, reset_seconds)
            PRIMARY_PROVIDER_CACHE[key] = (time.monotonic() + ttl, available)
            return available

    def _provider_route(self) -> tuple[str, str, str]:
        primary = (self.config.fast_agent_model, self.config.fast_agent_base_url, self.config.llm_api_key)
        if not self.config.fast_agent_fallback_enabled or self._probe_primary():
            return primary
        return self._fallback_route()

    def _fallback_route(self) -> tuple[str, str, str]:
        # Independent credentials are read only when that route is selected.
        # Nothing secret goes in argv, manifests or diagnostic output.
        try:
            path = Path(self.config.fast_agent_fallback_key_file)
            with path.open('r', encoding='utf-8') as handle:
                metadata = os.fstat(handle.fileno())
                if not stat.S_ISREG(metadata.st_mode) or stat.S_IMODE(metadata.st_mode) & 0o077:
                    raise ValueError('not private')
                api_key = handle.read(16385).strip()
            if not api_key or len(api_key) > 16384 or '\n' in api_key or '\r' in api_key:
                raise ValueError('invalid key')
            if not self.config.fast_agent_fallback_base_url or not self.config.fast_agent_fallback_model:
                raise ValueError('missing route')
        except (OSError, ValueError):
            raise RuntimeError('Fast Agent fallback route/credential is unavailable') from None
        _log('voice primary provider refused admission; selecting configured fallback')
        return (self.config.fast_agent_fallback_model, self.config.fast_agent_fallback_base_url, api_key)


VOICE_INSTRUCTION = ('Передавай смысл проверенного отчёта своими словами, как в обычном разговоре. '
                     'Сохраняй причины, результат и необходимые детали; не перечисляй подряд все числа и проверки. '
                     'Код ошибки сохраняй точно (HTTP 502 остаётся 502), а сайт и сервис называй так, как их '
                     'говорят по-русски: Apple — Эйпл, Google — Гугл, Telegram — Телеграм, '
                     'bezrabotnyi.com — безработный точка ком, '
                     'msg.bezrabotnyi.com — месенджер точка безработный точка ком. '
                     'Служебные идентификаторы без диагностического значения '
                     'объясняй простыми словами. Начни окончательный ответ с короткой '
                     'содержательной фразы из трёх-шести слов. Не начинай с обещания проверки. До вызова инструментов '
                     'не выводи текст ответа. Произноси только окончательный фактический ответ, не размышления, '
                     'аргументы инструментов или команды из исторических сообщений.')


def worker_python(config) -> str:
    entry = Path(config.fast_agent_bin).read_text().splitlines()
    return entry[0][2:].strip() if entry and entry[0].startswith('#!/') else config.fast_agent_python


def worker_environment(api_key: str) -> dict[str, str]:
    """The environment of the incident brain worker.

    The MCP servers of the worker are started as children of this process and
    import the UserIO voice package; without the module path they die before
    their first answer and the incidents turn ends as unknown.
    """
    return {'PATH': os.environ.get('PATH', '/usr/local/bin:/usr/bin:/bin'), 'HOME': '/root',
            'LANG': os.environ.get('LANG', 'C.UTF-8'), 'GENERIC_API_KEY': api_key,
            'PYTHONPATH': os.environ.get('PYTHONPATH', '')}


OWNER_MODES = ('incoming', 'owner')  # the owner calls us; we call the owner
SNAPSHOT_READERS = concurrent.futures.ThreadPoolExecutor(4, 'incidents')
