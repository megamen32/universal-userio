//! Terminal event and callback decision from the original consumed-session
//! host proof. Does not publish events, own a socket or authorize a call.
pub fn voice_terminal_plan(
    reason: &str,
    host_answered: Option<bool>,
    explicit: bool,
) -> (Option<&'static str>, &'static str) {
    let reason_text = match reason {
        "no_recognized_speech_timeout" => {
            Some("Звонок завершён после переспроса: речь собеседника не удалось распознать.")
        }
        "outgoing_quiet_timeout" => Some(
            "Собеседник замолчал: помощник спросил, здесь ли он, попрощался и завершил звонок.",
        ),
        _ => None,
    };
    let close = if explicit {
        "explicit"
    } else if host_answered == Some(false) {
        "local"
    } else {
        "none"
    };
    (reason_text, close)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_existing_close_authority() {
        assert_eq!(
            voice_terminal_plan("audio_socket_closed", None, false),
            (None, "none")
        );
        assert_eq!(
            voice_terminal_plan("audio_socket_closed", Some(true), false),
            (None, "none")
        );
        assert_eq!(
            voice_terminal_plan("audio_socket_closed", Some(false), false),
            (None, "local")
        );
        assert_eq!(
            voice_terminal_plan("audio_socket_closed", None, true),
            (None, "explicit")
        );
        assert_eq!(
            voice_terminal_plan("audio_socket_closed", Some(true), true),
            (None, "explicit")
        );
        assert!(
            voice_terminal_plan("outgoing_quiet_timeout", Some(false), false)
                .0
                .unwrap()
                .contains("попрощался")
        );
    }
}
