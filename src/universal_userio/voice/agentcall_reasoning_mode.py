"""Selected existing caller mode/status decisions; call authority is not created here."""
import re
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_reasoning_mode_for,
)


def reasoning_command(text: str) -> str | None:
    phrase = " ".join(re.findall(r"[а-яё]+", text.casefold().replace("ё", "е")))
    match = re.fullmatch(
        r"(?:(?:слушай|ну|да|хорошо|давай|пожалуйста) )*"
        r"(включи|включите|выключи|выключите|отключи|отключите) "
        r"(?:размышление|размышления|глубокое размышление|глубокие размышления)"
        r"(?: пожалуйста)?", phrase,
    )
    if match is None:
        return None
    return "deep" if match.group(1).startswith("включ") else "fast"


def reasoning_status_answer(text: str, effort: str) -> str:
    phrase = " ".join(re.findall(r"[а-яё]+", text.casefold().replace("ё", "е")))
    prefix = r"(?:(?:я спрашивал|я спрашиваю) )?(?:(?:у тебя|у вас) )?(?:сейчас )?"
    if re.fullmatch(
        prefix + r"(?:(?:размышление|размышления) (?:сейчас )?(?:включены|выключены|включено|выключено)"
        r"|(?:включены|выключены|включено|выключено) (?:ли )?(?:размышление|размышления))(?: или нет)?",
        phrase,
    ) is None:
        return ""
    return (
        "Сейчас быстрый режим. У этой модели размышления остаются на минимальном уровне."
        if effort == "low" else "Сейчас глубокий режим, с усиленными размышлениями."
    )


def legacy_reasoning_decision(text, effort):
    mode = reasoning_command(text)
    if mode is not None:
        return mode, ("Включил глубокий режим." if mode == "deep" else "Переключил на быстрый режим.")
    return None, reasoning_status_answer(text, effort)


def reasoning_decision(text, effort):
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return legacy_reasoning_decision(text, effort)
    native = native_voice_reasoning_mode_for(evaluate)
    if native is None:
        raise CoreBindingError()
    return native(text, effort)
