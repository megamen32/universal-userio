"""One snippet through the GPT Admin hub."""
import json
import os
import urllib.error
import urllib.request
from typing import Any, Mapping


def gptadmin_exec(code: str, *, timeout: float = 25, keys: Mapping[str, str] = os.environ) -> Any:
    """Run one snippet through the same GPT Admin hub the owner's other agents use."""
    url, token = keys.get('GPTADMIN_MCP_URL', ''), keys.get('GPTADMIN_MCP_TOKEN', '')
    if not url or not token:
        raise RuntimeError('GPT Admin is not connected to this call')
    body = {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
            'params': {'name': 'exec', 'arguments': {'code': code, 'timeout_ms': int(timeout * 1000) - 3000}}}
    request = urllib.request.Request(url, data=json.dumps(body).encode(), headers={
        'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json',
        'Accept': 'application/json, text/event-stream', 'MCP-Protocol-Version': '2025-06-18'})
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            text = response.read().decode()
    except urllib.error.HTTPError as error:
        raise RuntimeError(f'GPT Admin HTTP {error.code}') from None
    if text.lstrip().startswith(('event:', 'data:')):
        text = [line[5:] for line in text.splitlines() if line.startswith('data:')][-1]
    answer = json.loads(text)
    if answer.get('error'):
        raise RuntimeError('GPT Admin: ' + str(answer['error'].get('message'))[:300])
    result = answer['result']
    data = result.get('structuredContent') or json.loads(result['content'][0]['text'])
    if result.get('isError') or data.get('status') == 'failed':
        raise RuntimeError('GPT Admin: ' + str((data.get('error') or {}).get('message') or data)[:300])
    return data.get('result')
