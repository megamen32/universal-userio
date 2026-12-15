use crate::provider::{self, Scope};
use opentele2_grammers::client::Invoker;
use serde_json::{json, Value};

pub struct NativeHttp<I> { pub invoker: I, pub scope: Scope, pub chat_id: String, pub peer_id: String }

impl<I: Invoker> NativeHttp<I> {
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
                        if let Some(messages) = value["messages"].as_array_mut() { for item in messages { self.project(item); } }
                        Ok(json!({"chat":{"id":self.chat_id,"source":"telegram","account_ref":account,"peer_id":self.peer_id,"messages":value["messages"]}}))
                    }, Err(e) => Err(e),
                }
            } else if let Some(message) = obj.get("message_id").and_then(Value::as_str) {
                let Some(native) = self.message_id(message) else { return error("forbidden") };
                provider::read(&self.invoker,&self.scope,account,native).await.map(|mut v| { self.project(&mut v); json!({"message":v}) })
            } else { return error("not_found") }
        } else if operation == "download" {
            let source = &input["message"]["source"];
            if source["account_ref"] != account || source["conversation_id"] != self.chat_id || source["peer_id"] != self.peer_id || source["channel"] != "telegram" { return error("forbidden"); }
            let Some(message_id) = source["message_id"].as_str().and_then(|id| self.message_id(id)) else { return error("invalid_request") };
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
}
