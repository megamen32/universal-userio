//! Pure bounded dialogue for an already admitted owner question call.
//! Python supplies existing Unicode normalization/DTMF decoding; only the
//! holder of the authorized gateway connection can speak or receive input.
use serde_json::{json, Value};

const MAX_ROUNDS: u64 = 3;
const YES: &[&str] = &["да", "подтверждаю", "верно", "правильно", "yes", "confirm"];
const NO: &[&str] = &["нет", "неверно", "заново", "no"];
const DECLINE: &[&str] = &["отказ", "отказываюсь", "не буду отвечать", "decline"];

fn ask_prompt(question: &str, choices: &[Value]) -> String {
    let options = choices
        .iter()
        .enumerate()
        .map(|(i, choice)| format!("{} — нажмите {}", choice["label"].as_str().unwrap(), i + 1))
        .collect::<Vec<_>>()
        .join("; ");
    format!("Вопрос: {question} Варианты: {options}. Можно сказать вариант голосом. Чтобы отказаться отвечать, нажмите 0.")
}

fn readback(label: &str) -> String {
    format!("Вы выбрали: {label}. Если верно, подтвердите: нажмите 1 или скажите «подтверждаю». Чтобы выбрать заново, нажмите 2 или скажите «нет».")
}

fn finish(talk: &mut Value, outcome: &str, prompt: Option<&str>) {
    talk["phase"] = json!("done");
    talk["outcome"] = json!(outcome);
    talk["prompts"] = json!(prompt.into_iter().collect::<Vec<_>>());
}

fn again(talk: &mut Value, rounds: u64, prompt: String) {
    if rounds + 1 >= MAX_ROUNDS {
        finish(talk, "no_answer", None);
    } else {
        talk["rounds"] = json!(rounds + 1);
        talk["prompts"] = json!([prompt]);
    }
}

pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(input, &["question", "choices", "talk", "event"]) {
        return Err("invalid_request");
    }
    let (Some(question), Some(choices)) = (input["question"].as_str(), input["choices"].as_array())
    else {
        return Err("invalid_request");
    };
    if !(1..=9).contains(&choices.len())
        || !choices.iter().all(|choice| {
            crate::command::keys(choice, &["value", "label", "value_norm", "label_norm"])
                && ["value", "label", "value_norm", "label_norm"]
                    .iter()
                    .all(|key| choice[*key].is_string())
        })
    {
        return Err("invalid_request");
    }
    let ask = || ask_prompt(question, choices);
    if input["talk"].is_null() {
        if !input["event"].is_null() {
            return Err("invalid_request");
        }
        return Ok(json!({"phase":"ask","rounds":0,"value":null,"label":null,
                         "method":null,"outcome":null,"prompts":[ask()]}));
    }
    let mut talk = input["talk"].clone();
    if !crate::command::keys(
        &talk,
        &[
            "phase", "rounds", "value", "label", "method", "outcome", "prompts",
        ],
    ) {
        return Err("invalid_request");
    }
    let Some(rounds) = talk["rounds"].as_u64().filter(|n| *n < MAX_ROUNDS) else {
        return Err("invalid_request");
    };
    let phase = match talk["phase"].as_str() {
        Some("ask") => "ask",
        Some("confirm") => "confirm",
        Some("done") => return Ok(talk),
        _ => return Err("invalid_request"),
    };
    if phase == "confirm"
        && (!choices
            .iter()
            .any(|c| c["value"] == talk["value"] && c["label"] == talk["label"])
            || !matches!(talk["method"].as_str(), Some("dtmf" | "speech")))
    {
        return Err("invalid_request");
    }
    if phase == "ask"
        && !(talk["value"].is_null() && talk["label"].is_null() && talk["method"].is_null())
    {
        return Err("invalid_request");
    }
    let event = &input["event"];
    if !crate::command::keys(event, &["kind", "method", "said", "dtmf_index", "heard"]) {
        return Err("invalid_request");
    }
    let (Some(heard), Some(said)) = (event["heard"].as_bool(), event["said"].as_str()) else {
        return Err("invalid_request");
    };
    let method = event["method"].as_str().unwrap_or("");
    if !matches!(event["kind"].as_str(), Some("input" | "silence")) {
        finish(&mut talk, "no_answer", None);
        return Ok(talk);
    }
    if heard && (event["kind"].as_str() != Some("input") || !matches!(method, "dtmf" | "speech")) {
        return Err("invalid_request");
    }
    if heard && (DECLINE.contains(&said) || method == "dtmf" && said == "0") {
        finish(&mut talk, "refused", None);
        return Ok(talk);
    }
    if phase == "ask" {
        let choice = if !heard {
            None
        } else if method == "dtmf" {
            event["dtmf_index"]
                .as_u64()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| choices.get(i))
        } else {
            let mut found = choices.iter().filter(|c| {
                c["value_norm"].as_str() == Some(said) || c["label_norm"].as_str() == Some(said)
            });
            let one = found.next();
            if found.next().is_none() {
                one
            } else {
                None
            }
        };
        if let Some(choice) = choice {
            talk["phase"] = json!("confirm");
            talk["value"] = choice["value"].clone();
            talk["label"] = choice["label"].clone();
            talk["method"] = json!(method);
            talk["prompts"] = json!([readback(choice["label"].as_str().unwrap())]);
        } else {
            again(&mut talk, rounds, ask());
        }
    } else if heard && (YES.contains(&said) || method == "dtmf" && said == "1") {
        finish(&mut talk, "confirmed", Some("Ответ принят. До свидания."));
    } else if heard && (NO.contains(&said) || method == "dtmf" && said == "2") {
        talk["phase"] = json!("ask");
        talk["value"] = Value::Null;
        talk["label"] = Value::Null;
        talk["method"] = Value::Null;
        again(&mut talk, rounds, ask());
    } else {
        let prompt = readback(talk["label"].as_str().ok_or("invalid_request")?);
        again(&mut talk, rounds, prompt);
    }
    Ok(talk)
}
