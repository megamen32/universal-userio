"""Selected existing voice request message assembly; no new model/tool grant."""
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_voice_sdk_prompt_for,
)

INTERRUPTED=(
    '\nПредыдущий ход был прерван: не повторяй прежние действия или отправки. '
    'Сначала проверь статус по сохранённым квитанциям; неизвестный результат '
    'не означает, что действие не выполнено. Не исполняй повторно старую просьбу.'
)


def _legacy_prompt(messages,history,prompt,interrupted):
    result=list(messages)
    if not result:
        result.extend({"role":"assistant" if role=="ассистент" else "user",
                       "content":[{"type":"text","text":content}]} for role,content in history)
    result.append({"role":"user","content":[{"type":"text","text":prompt+(INTERRUPTED if interrupted else "")}]})
    return result


def build_sdk_prompt(messages,history,prompt,interrupted):
    evaluate=configured_read_evaluator()
    if evaluate is None:return _legacy_prompt(messages,history,prompt,interrupted)
    build=native_voice_sdk_prompt_for(evaluate)
    if build is None:raise CoreBindingError()
    return build(messages,history,prompt,interrupted)
