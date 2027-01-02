"""Selected existing remote caller close decision; never invokes hangup itself."""
import re
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_hangup_request_for,
)


def legacy_remote_requests_hangup(text: str) -> bool:
    """Accept a complete remote end request, never an agent-generated goodbye."""
    if len(text) > 512:
        return False
    sentences = [part.strip() for part in re.split(r"[.!?]+", text) if part.strip()]
    if len(sentences) > 1 and legacy_remote_requests_hangup(sentences[-1]):
        return True
    phrase = " ".join(re.findall(r"[а-яё]+", text.casefold().replace("ё", "е")))
    if re.search(
        r"\b(?:не|пока не|не надо|не нужно)\s+"
        r"(?:сбрасывай(?:те)?|сбрось(?:те)?|сбрасывать|завершай(?:те)?|завершать)\b",
        phrase,
    ):
        return False
    if re.search(
        r"\b(?:почему|зачем|когда)\b.{0,48}\b"
        r"(?:сбросил(?:ся|ась)?|сбросили|завершил(?:ся|ась)?|завершили)\b",
        phrase,
    ):
        return False
    exact = re.fullmatch(
        r"(?:(?:а|ну|да|готов|хорошо|ладно|все|так что|супер|спасибо|пожалуйста) )*"
        r"(?:"
        r"сбрось(?:те)?(?: (?:звонок|вызов))?(?: сам| сама)?|сбрасывай(?:те)?|"
        r"(?:заверши|завершите|закончи|закончите) (?:звонок|вызов|разговор)|"
        r"(?:ты не сбросишь|вы не сбросите)(?: (?:звонок|вызов))?(?: сам| сами)?|"
        r"(?:давай |давайте )?(?:пока|до свидания)"
        r")(?: (?:пожалуйста|спасибо))*",
        phrase,
    )
    if exact is not None:
        return True
    if re.fullmatch(
        r"(?:ты|вы)\s+(?:можешь|можете)\s+(?:сам(?:а|и)?\s+)?"
        r"(?:сбросить(?:\s+(?:звонок|вызов))?|"
        r"(?:завершить|закончить)(?:\s+(?:звонок|вызов|разговор))?)",
        phrase,
    ):
        return True
    if re.fullmatch(
        r"(?:ты|вы)\s+не\s+"
        r"(?:сбрасываешь|сбрасываете|завершаешь|завершаете)\s+"
        r"(?:звонок|вызов|разговор)",
        phrase,
    ):
        return True
    return re.search(
        r"\b(?:"
        r"(?:ты|вы|мы)\s+(?:должен|должна|должны)\s+(?:сам(?:а|и)?\s+)?"
        r"(?:сбросить|завершить|закончить)(?:\s+(?:звонок|вызов|разговор))?|"
        r"сбрасывай(?:те)?|сбрось(?:те)?(?:\s+(?:звонок|вызов))?|"
        r"(?:заверши|завершите|закончи|закончите)\s+(?:звонок|вызов|разговор)"
        r")\b",
        phrase,
    ) is not None


def remote_requests_hangup(text):
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return legacy_remote_requests_hangup(text)
    native = native_voice_hangup_request_for(evaluate)
    if native is None:
        raise CoreBindingError()
    return native(text)
