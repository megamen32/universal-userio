//! MAX catalog presentation from already fetched, normalized contact/chat fields.
//! No provider lookup, account authority, credentials or message effects.
use crate::command::keys;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !keys(input, &["own", "users", "chats"]) {
        return Err("invalid_input");
    }
    let (Some(own), Some(users), Some(chats)) = (
        input["own"].as_str(), input["users"].as_array(), input["chats"].as_array(),
    ) else {
        return Err("invalid_input");
    };
    let mut names = BTreeMap::new();
    for user in users {
        if !keys(user, &["id", "name"]) {
            return Err("invalid_input");
        }
        let (Some(id), Some(name)) = (user["id"].as_str(), user["name"].as_str()) else {
            return Err("invalid_input");
        };
        names.insert(id, name);
    }
    let mut titles = Map::new();
    for chat in chats {
        if !keys(chat, &["id", "title", "participants"]) {
            return Err("invalid_input");
        }
        let (Some(id), Some(title), Some(participants)) = (
            chat["id"].as_str(), chat["title"].as_str(), chat["participants"].as_array(),
        ) else {
            return Err("invalid_input");
        };
        let mut other = None;
        for candidate in participants {
            let Some(candidate) = candidate.as_str() else {
                return Err("invalid_input");
            };
            if other.is_none() && candidate != own {
                other = Some(candidate);
            }
        }
        let title = if !title.is_empty() {
            title
        } else if id == "0" {
            "Избранное"
        } else {
            // Legacy first non-owner participant, even if a later one is known.
            names.get(other.unwrap_or("")).copied().filter(|name| !name.is_empty()).unwrap_or(id)
        };
        titles.insert(id.to_owned(), json!(title));
    }
    Ok(json!({"titles": titles}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_title_precedence_and_last_duplicate_win() {
        let input = json!({"own":"7", "users":[
            {"id":"42","name":"Alice"},{"id":"99","name":"Old"},
            {"id":"99","name":"Latest"}], "chats":[
            {"id":"0","title":"","participants":["7","42"]},
            {"id":"10","title":"","participants":["7","42","99"]},
            {"id":"11","title":"","participants":["77","42"]},
            {"id":"12","title":"Explicit","participants":["99"]},
            {"id":"13","title":"","participants":["99"]},
            {"id":"10","title":"Replacement","participants":["42"]},
            {"id":"None","title":"","participants":[]}]});
        assert_eq!(evaluate(&input), Ok(json!({"titles":{
            "0":"Избранное","10":"Replacement","11":"11","12":"Explicit",
            "13":"Latest","None":"None"}})));
    }

    #[test]
    fn malformed_fields_are_rejected() {
        assert_eq!(evaluate(&json!({"own":"7","users":[],"chats":[
            {"id":"1","title":"","participants":[8]}]})), Err("invalid_input"));
    }
}
