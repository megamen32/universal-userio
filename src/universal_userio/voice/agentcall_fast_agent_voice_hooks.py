"""FastAgent AgentCard hooks using its public StreamChunk/listener API.

Only assistant text crosses this pipe. Reasoning and tool arguments never do.
The CLI still owns its tool loop, admission, history and result export.
"""
import json
import os
import re
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))


def emit(record):
    record = dict(record, at=time.monotonic())
    path = Path(os.environ['AGENTCALL_STREAM_PATH'])
    if path.parent != Path('/run/agentcall/fast-agent') or not path.name.endswith('.stream.jsonl'):
        raise ValueError('invalid voice stream path')
    fd = os.open(path, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o600)
    with os.fdopen(fd, 'w') as handle:
        handle.write(json.dumps(record, ensure_ascii=False) + '\n')


async def before_llm_call(ctx):
    state = {'tool': False, 'removers': []}
    ctx.agent.agentcall_voice_stream = state
    emit({'event': 'start'})

    def text(chunk):
        if chunk.event == 'rollback':
            emit({'event': 'rollback'})
        elif chunk.event == 'delta' and not chunk.is_reasoning and not state['tool']:
            emit({'event': 'text', 'text': chunk.text})

    def tool(event, payload):
        if event in {'start', 'delta'}:
            state['tool'] = True
            emit({'event': 'tool'})

    state['removers'] = [ctx.agent.llm.add_stream_listener(text),
                         ctx.agent.llm.add_tool_stream_listener(tool)]


async def after_llm_call(ctx):
    state = getattr(ctx.agent, 'agentcall_voice_stream', {})
    for remove in state.get('removers', []):
        remove()
    # Stop reason/tool payload are not speech. Only the text tail of a normal
    # assistant completion is flushed; tool turns are discarded.
    emit({'event': 'end', 'final': ctx.is_turn_complete and not bool(ctx.message.tool_calls)})


def _access():
    from agentcall_voice_access import CallAccess
    path = os.environ.get('AGENTCALL_ACCESS_STATE', '')
    return CallAccess(Path(path)) if path else None


def _turn():
    return json.loads(Path(os.environ['AGENTCALL_TURN_CONTEXT']).read_text())


async def before_tool_call(ctx):
    """Every action of the voice passes here, before any server hears of it."""
    access = _access()
    if access is None:
        return
    from agentcall_voice_access import READ, journal
    turn, refusals = _turn(), []
    for call in (ctx.message.tool_calls or {}).values():
        kind, refusal = access.check(call.params.name, call.params.arguments, turn.get('current_utterance', ''))
        if kind != READ or refusal:
            journal(turn=turn.get('turn_id'), heard=turn.get('current_utterance'), tool=call.params.name,
                    arguments=call.params.arguments or {}, kind=kind, outcome='refused' if refusal else 'started')
        if refusal:
            refusals.append(refusal)
    if refusals:
        # No call of the batch runs; after_tool_call hands the reason to the model.
        ctx.agent.agentcall_refusal = refusals[0]
        raise PermissionError(refusals[0])


async def after_tool_call(ctx):
    access = _access()
    if access is None:
        return
    refusal = ctx.agent.__dict__.pop('agentcall_refusal', None)
    if refusal:
        # The SDK would end the turn and read its own error aloud. Our reason is an
        # ordinary answer to the call: the model says it in its own words.
        from mcp.types import TextContent
        ctx.message.channels, ctx.message.content = None, []
        for result in (ctx.message.tool_results or {}).values():
            result.content = [TextContent(type='text', text=refusal)]
        return
    from agentcall_voice_access import journal
    turn = _turn()
    for call_id, result in (getattr(ctx.message, 'tool_results', None) or {}).items():
        text = ' '.join(getattr(item, 'text', '') or '' for item in result.content or [])
        journal(turn=turn.get('turn_id'), call=call_id, outcome='error' if getattr(result, 'is_error', None) else 'done', result=text)
        running = re.search(r'"running_command"\s*:\s*"([\w.:-]+)"', text)
        if running:
            access.add_job({'id': running.group(1), 'heard': turn.get('current_utterance', '')[:200]})
