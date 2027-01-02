"""Selected terminal event projection and close action within retained call authority."""
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_terminal_plan_for,
)


def authorized_close_action(host_answered, explicit):
    if explicit:
        return 'explicit'
    return 'local' if host_answered is False else 'none'


def legacy_terminal_plan(reason, host_answered, explicit):
    reason_text = None
    if reason == 'no_recognized_speech_timeout':
        reason_text = 'Звонок завершён после переспроса: речь собеседника не удалось распознать.'
    elif reason == 'outgoing_quiet_timeout':
        reason_text = 'Собеседник замолчал: помощник спросил, здесь ли он, попрощался и завершил звонок.'
    return reason_text, authorized_close_action(host_answered, explicit)


def terminal_plan(reason, host_answered, explicit):
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return legacy_terminal_plan(reason, host_answered, explicit)
    native = native_voice_terminal_plan_for(evaluate)
    if native is None:
        raise CoreBindingError()
    reason_text, action = native(reason, host_answered, explicit)
    # The companion cannot expand the actual existing transport authority.
    if action != authorized_close_action(host_answered, explicit):
        raise CoreBindingError()
    return reason_text, action
