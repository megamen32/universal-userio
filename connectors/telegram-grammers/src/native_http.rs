use crate::provider::{self, Scope};
use opentele2_grammers::client::Invoker;
use serde_json::{json, Value};

pub trait StoredProjection {
    fn chat(&self, id: &str) -> Option<Value>;
    fn message(&self, id: &str) -> Option<Value>;
}
pub struct NativeHttp<I, S> { pub invoker: I, pub scope: Scope, pub chat_id: String, pub peer_id: String, pub stored: S }

impl<I: Invoker, S: StoredProjection> NativeHttp<I, S> {
    pub async fn execute(&self, request: &Value) -> Value {
        let id = request["request_id"].as_str().unwrap_or("");
        let error = |code| json!({"version":1,"request_id":id,"ok":false,"error":{"code":code,"effect":"none"}});
        if request["version"] != 1 || id.is_empty() { return error("invalid_request"); }
        let account = request["account_ref"].as_str().unwrap_or("");
        if account != self.scope.account_ref { return error("forbidden"); }
        let input = &request["input"];
        let operation = request["operation"].as_str().unwrap_or("");
        let result = if operation == "channels.read" {
            let Some(obj) = input.as_object().filter(|v| v.len()==1) else { return error("invalid_request") };
            if obj.get("chat_id").and_then(Value::as_str) == Some(&self.chat_id) {
                match provider::history(&self.invoker,&self.scope,account,50).await {
                    Ok(mut value) => {
                        let Some(mut chat) = self.stored.chat(&self.chat_id).filter(|c| c["account_ref"]==account && c["peer_id"]==self.peer_id && c["source"]=="telegram") else { return error("not_found") };
                        let Some(messages) = value["messages"].as_array_mut() else { return error("unavailable") };
                        let mut projected = Vec::new();
                        for item in messages {
                            self.project(item);
                            let Some(id) = item["message_id"].as_str() else { return error("unavailable") };
                            let Some(mut stored) = chat["messages"].as_array().and_then(|ms| ms.iter().find(|m| m["message_id"]==id)).cloned() else { return error("not_found") };
                            Self::overlay(&mut stored,item);
                            projected.push(stored);
                        }
                        chat["messages"] = json!(projected);
                        Ok(json!({"chat":chat}))
                    }, Err(e) => Err(e),
                }
            } else if let Some(message) = obj.get("message_id").and_then(Value::as_str) {
                let Some(native) = self.message_id(message) else { return error("forbidden") };
                let Some(mut stored) = self.stored.message(message).filter(|m| m["source"]=="telegram" && m["conversation_id"]==self.chat_id) else { return error("not_found") };
                provider::read(&self.invoker,&self.scope,account,native).await.map(|v| { Self::overlay(&mut stored,&v); json!({"message":stored}) })
            } else { return error("not_found") }
        } else if operation == "download" {
            let source = &input["message"]["source"];
            if source["account_ref"] != account || source["conversation_id"] != self.chat_id || source["peer_id"] != self.peer_id || source["channel"] != "telegram" { return error("forbidden"); }
            let Some(message_id) = source["message_id"].as_str().and_then(|id| self.message_id(id)) else { return error("invalid_request") };
            if !self.stored.message(source["message_id"].as_str().unwrap_or("")).is_some_and(|m| m["conversation_id"]==self.chat_id && m["source"]=="telegram") { return error("not_found"); }
            if source["provider_message_id"].as_str().and_then(|id| id.parse::<i32>().ok()) != Some(message_id) { return error("invalid_request"); }
            let Some(index) = input["attachment_index"].as_u64().and_then(|i| usize::try_from(i).ok()) else { return error("invalid_request") };
            let Some(selected) = input["message"]["media"].as_array().and_then(|items| items.iter().find(|item| item["attachment_index"].as_u64()==Some(index as u64) && item["message_id"]==source["message_id"] && item["kind"]=="document")) else { return error("invalid_request") };
            if selected["filename"].as_str().is_none_or(str::is_empty) || selected["content_type"].as_str().is_none_or(str::is_empty) || selected["size"].as_u64().is_none() { return error("invalid_request"); }
            match provider::fetch(&self.invoker,&self.scope,account,message_id).await {
                Ok(message) => match provider::download(&self.invoker,&self.scope,account,&message,index).await {
                    Ok(data) if data["filename"]==selected["filename"] && data["mimeType"]==selected["content_type"] && data["bytes"]==selected["size"] => Ok(data),
                    Ok(_) => Err(provider::Error::Forbidden), Err(e) => Err(e),
                }, Err(e) => Err(e),
            }
        } else { return error("unsupported_operation") };
        match result {
            Ok(result) => json!({"version":1,"request_id":id,"ok":true,"effect":"accepted","result":result}),
            Err(provider::Error::Forbidden) => error("forbidden"),
            Err(provider::Error::NotFound) => error("not_found"),
            Err(provider::Error::Unsupported) => error("unsupported_operation"),
            Err(provider::Error::Unavailable) => error("unavailable"),
        }
    }

    fn message_id(&self, id: &str) -> Option<i32> {
        id.strip_prefix(&format!("{}|{}:",self.scope.account_ref,self.peer_id))?.parse::<i32>().ok().filter(|n| *n>0)
    }

    fn project(&self, value: &mut Value) {
        if let Some(id) = value["message_id"].as_str() { value["message_id"] = json!(format!("{}|{}:{}",self.scope.account_ref,self.peer_id,id)); }
        value["conversation_id"] = json!(self.chat_id);
    }
    fn overlay(stored: &mut Value, native: &Value) {
        stored["body"] = native["body"].clone();
        stored["received_at"] = native["received_at"].clone();
        if let Some(poll) = native.get("poll") { stored["poll"] = poll.clone(); }
    }
}
