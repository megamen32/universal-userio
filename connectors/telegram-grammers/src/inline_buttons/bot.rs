//! The dedicated helper has no user session and never sends chat messages.
use super::{journal::Journal, Intent, Result};
use serde_json::{json, Value};
use std::{io::Read, path::Path, time::Duration};

pub(super) fn answer(query: &Value, actor: i64, key: &str, intent: &Intent) -> Option<Value> {
    if query["from"]["id"].as_i64() != Some(actor) || query["query"].as_str() != Some(key) {
        return None;
    }
    let id = query["id"].as_str().filter(|s| !s.is_empty())?;
    let buttons: Vec<_> = intent
        .buttons
        .iter()
        .enumerate()
        .map(|(i, b)| json!({"text":b.text,"callback_data":format!("{key}:{i}")}))
        .collect();
    Some(
        json!({"inline_query_id":id,"is_personal":true,"cache_time":0,"results":[{
            "type":"article","id":key,"title":"UserIO reminder",
            "input_message_content":{"message_text":intent.text,"link_preview_options":{"is_disabled":true}},
            "reply_markup":{"inline_keyboard":[buttons]}
        }]}),
    )
}

pub(super) fn callback(query: &Value) -> Option<(&str, i64, &str, usize)> {
    let tap = query["id"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 128)?;
    let actor = query["from"]["id"].as_i64().filter(|id| *id > 0)?;
    query["inline_message_id"]
        .as_str()
        .filter(|s| !s.is_empty())?;
    let data = query["data"].as_str().filter(|s| s.len() <= 64)?;
    let (key, idx) = data.split_once(':')?;
    let index: usize = idx.parse().ok()?;
    (key.starts_with("uib_") && format!("{key}:{index}") == data)
        .then_some((tap, actor, key, index))
}

pub(super) struct Bot {
    token: String,
    agent: ureq::Agent,
    pub id: i64,
    pub username: String,
}

impl Bot {
    pub fn open(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path).map_err(|_| "unavailable")?;
        let token = raw.trim();
        let valid = token.split_once(':').is_some_and(|(id, secret)| {
            id.parse::<i64>().is_ok_and(|n| n > 0)
                && !secret.is_empty()
                && secret
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        });
        if !valid {
            return Err("unavailable");
        }
        let mut bot = Self {
            token: token.into(),
            agent: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(3))
                .build(),
            id: 0,
            username: String::new(),
        };
        let me = bot.call("getMe", &json!({}))?;
        bot.id = me["id"].as_i64().filter(|n| *n > 0).ok_or("unavailable")?;
        if me["is_bot"] != true || me["supports_inline_queries"] != true {
            return Err("unavailable");
        }
        bot.username = me["username"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("unavailable")?
            .into();
        Ok(bot)
    }

    fn call(&self, method: &str, data: &Value) -> Result<Value> {
        // Never propagate transport errors (they may embed the authenticated URL).
        let response = self
            .agent
            .post(&format!(
                "https://api.telegram.org/bot{}/{method}",
                self.token
            ))
            .set("Content-Type", "application/json")
            .send_string(&data.to_string())
            .map_err(|_| "unavailable")?;
        let mut body = Vec::new();
        response
            .into_reader()
            .take(262_145)
            .read_to_end(&mut body)
            .map_err(|_| "unavailable")?;
        if body.len() > 262_144 {
            return Err("unavailable");
        }
        let reply: Value = serde_json::from_slice(&body).map_err(|_| "unavailable")?;
        if reply["ok"] != true {
            return Err("unavailable");
        }
        reply.get("result").cloned().ok_or("unavailable")
    }

    pub fn advance(&self, offset: i64) -> Result<bool> {
        self.call(
            "getUpdates",
            &json!({"offset":offset,"limit":1,"timeout":0}),
        )?
        .as_array()
        .map(|updates| !updates.is_empty())
        .ok_or("unavailable")
    }

    pub fn pump(
        &self,
        journal: &Journal,
        offset: Option<i64>,
        wait: u8,
        pending: Option<(i64, &str, &Intent)>,
    ) -> Result<Option<i64>> {
        let mut input =
            json!({"limit":1,"timeout":wait,"allowed_updates":["inline_query","callback_query"]});
        if let Some(n) = offset {
            input["offset"] = json!(n);
        }
        let updates = self.call("getUpdates", &input)?;
        let mut next = offset;
        for update in updates.as_array().ok_or("unavailable")? {
            let after = update["update_id"]
                .as_i64()
                .and_then(|n| n.checked_add(1))
                .ok_or("unavailable")?;
            if let Some((actor, key, intent)) = pending {
                if let Some(result) = answer(&update["inline_query"], actor, key, intent) {
                    // A replay for an expired query must not block a newer query or any tap.
                    let _ = self.call("answerInlineQuery", &result);
                }
            }
            if journal.record(&update["callback_query"], self.id)? {
                // Receipt is committed before the UI acknowledgement. Non-critical:
                // a stale acknowledgement must not drop an already stored event.
                let _ = self.call(
                    "answerCallbackQuery",
                    &json!({"callback_query_id":update["callback_query"]["id"]}),
                );
            }
            next = Some(next.map_or(after, |n| n.max(after)));
        }
        Ok(next)
    }
}
