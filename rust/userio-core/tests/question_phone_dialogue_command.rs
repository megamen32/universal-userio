use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn transition(talk: Value, event: Value) -> Value {
    let output = execute_pure(&json!({
        "version":1,"request_id":"dialogue-fixture","operation":"question.phone_dialogue",
        "input":{"question":"Deploy?","choices":[
            {"value":"yes","label":"Да","value_norm":"yes","label_norm":"да"},
            {"value":"no","label":"Нет","value_norm":"no","label_norm":"нет"}
        ],"talk":talk,"event":event}
    }));
    assert_eq!(output["ok"], true);
    output["result"].clone()
}

fn event(kind: &str, method: &str, said: &str, index: Value, heard: bool) -> Value {
    json!({"kind":kind,"method":method,"said":said,"dtmf_index":index,"heard":heard})
}

#[test]
fn actual_question_readback_and_confirmation() {
    let open = transition(Value::Null, Value::Null);
    assert_eq!(open["phase"], "ask");
    assert_eq!(open["prompts"][0], "Вопрос: Deploy? Варианты: Да — нажмите 1; Нет — нажмите 2. Можно сказать вариант голосом. Чтобы отказаться отвечать, нажмите 0.");
    let chosen = transition(open, event("input", "dtmf", "2", json!(2), true));
    assert_eq!(chosen["phase"], "confirm");
    assert_eq!(chosen["value"], "no");
    assert_eq!(chosen["prompts"][0], "Вы выбрали: Нет. Если верно, подтвердите: нажмите 1 или скажите «подтверждаю». Чтобы выбрать заново, нажмите 2 или скажите «нет».");
    let confirmed = transition(
        chosen,
        event("input", "speech", "подтверждаю", Value::Null, true),
    );
    assert_eq!(confirmed["outcome"], "confirmed");
    assert_eq!(confirmed["value"], "no");
    assert_eq!(confirmed["method"], "dtmf");
    assert_eq!(confirmed["prompts"][0], "Ответ принят. До свидания.");
}

#[test]
fn silence_reselection_decline_and_hangup_never_confirm() {
    let open = transition(Value::Null, Value::Null);
    let chosen = transition(
        open.clone(),
        event("input", "speech", "да", Value::Null, true),
    );
    let reselect = transition(
        chosen.clone(),
        event("input", "dtmf", "2", Value::Null, true),
    );
    assert_eq!(reselect["phase"], "ask");
    assert_eq!(reselect["value"], Value::Null);
    assert_eq!(reselect["rounds"], 1);
    let silence = event("silence", "", "", Value::Null, false);
    let retry = transition(reselect, silence.clone());
    let done = transition(retry, silence);
    assert_eq!(done["outcome"], "no_answer");
    assert_eq!(done["rounds"], 2);
    let refused = transition(
        chosen.clone(),
        event("input", "dtmf", "0", Value::Null, true),
    );
    assert_eq!(refused["outcome"], "refused");
    let hangup = transition(chosen, event("hangup", "", "", Value::Null, false));
    assert_eq!(hangup["outcome"], "no_answer");
    let ambiguous = transition(open, event("input", "speech", "maybe", Value::Null, true));
    assert_eq!(ambiguous["phase"], "ask");
    assert_eq!(ambiguous["rounds"], 1);
}
