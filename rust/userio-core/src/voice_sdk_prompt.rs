//! Existing voice turn prompt assembly. Opaque native SDK receipt dictionaries
//! remain in their original caller objects, never projected into new authority.
const INTERRUPTED:&str="\nПредыдущий ход был прерван: не повторяй прежние действия или отправки. Сначала проверь статус по сохранённым квитанциям; неизвестный результат не означает, что действие не выполнено. Не исполняй повторно старую просьбу.";

pub struct VoiceSdkPromptPlan {
    pub fallback: Vec<(&'static str, String)>,
    pub user: String,
}

pub fn voice_sdk_prompt_plan(
    has_messages: bool,
    history: Vec<(String, String)>,
    mut user: String,
    interrupted: bool,
) -> VoiceSdkPromptPlan {
    let fallback = if has_messages {
        vec![]
    } else {
        history
            .into_iter()
            .map(|(role, text)| {
                (
                    if role == "ассистент" {
                        "assistant"
                    } else {
                        "user"
                    },
                    text,
                )
            })
            .collect()
    };
    if interrupted {
        user.push_str(INTERRUPTED);
    }
    VoiceSdkPromptPlan { fallback, user }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_fallback_roles_and_interruption() {
        let history = vec![
            ("ассистент".into(), "opening".into()),
            ("пользователь".into(), "old".into()),
        ];
        let plan = voice_sdk_prompt_plan(false, history.clone(), "current".into(), true);
        assert_eq!(
            plan.fallback,
            vec![("assistant", "opening".into()), ("user", "old".into())]
        );
        assert_eq!(plan.user, format!("current{INTERRUPTED}"));
        let plan = voice_sdk_prompt_plan(true, history, "current".into(), false);
        assert!(plan.fallback.is_empty());
        assert_eq!(plan.user, "current");
    }
}
