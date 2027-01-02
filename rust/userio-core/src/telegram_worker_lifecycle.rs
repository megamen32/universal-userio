//! Pure lifecycle for one already admitted Telegram worker connection.
use serde_json::{json, Value};

pub(crate) fn dial(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(input, &["attempted", "stopping", "terminal"]) {
        return Err("invalid_request");
    }
    let (Some(attempted), Some(stopping), Some(terminal)) = (
        input["attempted"].as_bool(),
        input["stopping"].as_bool(),
        input["terminal"].as_bool(),
    ) else {
        return Err("invalid_request");
    };
    Ok(
        json!({"action":if attempted {"duplicate"} else if stopping || terminal {"refuse"} else {"allow"}}),
    )
}

pub(crate) fn lifecycle(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(input, &["status", "answered", "kind", "rpc_attempted"]) {
        return Err("invalid_request");
    }
    let (Some(status), Some(answered), Some(kind), Some(attempted)) = (
        input["status"].as_str(),
        input["answered"].as_bool(),
        input["kind"].as_str(),
        input["rpc_attempted"].as_bool(),
    ) else {
        return Err("invalid_request");
    };
    if !matches!(
        status,
        "accepted" | "ringing" | "active" | "completed" | "unanswered" | "unknown" | "failed"
    ) {
        return Err("invalid_request");
    }
    let active = matches!(status, "accepted" | "ringing" | "active");
    let plan = |action: &str, state: &str, answer: bool| json!({"action":action,"status":state,"answered":answer});
    let ignore = || plan("ignore", status, answered);
    match kind {
        "disconnect" => Ok(plan(
            "apply",
            if active {
                if attempted {
                    "unknown"
                } else {
                    "failed"
                }
            } else {
                status
            },
            answered,
        )),
        "ended" if !matches!(status, "completed" | "unanswered" | "unknown") => Ok(plan(
            "apply",
            if answered { "completed" } else { "unanswered" },
            answered,
        )),
        "ended" => Ok(ignore()),
        "prepared" if active && status != "active" => Ok(plan("apply", "ringing", answered)),
        "connected" | "active" if active => Ok(plan("apply", "active", true)),
        "prepared" | "connected" | "active" => Ok(ignore()),
        _ => Err("invalid_request"),
    }
}


/// Stateful custody for one actual connector IPC reader. Futures and MTProto
/// effects stay in the original Python adapter; no account authority here.
#[derive(Default)]
pub struct TelegramConnectorRpc {
    sequence:u64,
    pending:std::collections::BTreeMap<String,bool>,
    update_sequence:u64,
    update:Option<u64>,
}

impl TelegramConnectorRpc {
    pub fn begin_rpc(&mut self)->Result<String,&'static str>{
        if self.pending.len()>=64{return Err("connector RPC queue exceeded");}
        self.sequence=self.sequence.checked_add(1).ok_or("connector RPC sequence exhausted")?;
        let key=self.sequence.to_string();
        self.pending.insert(key.clone(),false);
        Ok(key)
    }
    pub fn accept_rpc(&mut self,key:&str)->bool{
        match self.pending.get_mut(key){
            Some(done) if !*done=>{*done=true;true}
            _=>false,
        }
    }
    pub fn end_rpc(&mut self,key:&str){self.pending.remove(key);}
    pub fn begin_update(&mut self)->Option<u64>{
        if self.update.is_some(){return None;}
        self.update_sequence=self.update_sequence.checked_add(1)?;
        self.update=Some(self.update_sequence);
        self.update
    }
    pub fn end_update(&mut self,token:u64){
        if self.update==Some(token){self.update=None;}
    }
}

#[cfg(test)]
mod connector_rpc_tests{
    use super::*;
    #[test]
    fn actual_requests_are_bounded_correlated_and_update_slot_independent(){
        let mut state=TelegramConnectorRpc::default();
        for n in 1..=64{assert_eq!(state.begin_rpc().unwrap(),n.to_string());}
        assert!(state.begin_rpc().is_err());
        let update=state.begin_update().unwrap();
        assert!(state.begin_update().is_none());
        assert!(!state.accept_rpc("foreign"));
        assert!(state.accept_rpc("1"));assert!(!state.accept_rpc("1"));
        assert!(state.begin_rpc().is_err()); // retain until future consumes
        state.end_rpc("1");assert_eq!(state.begin_rpc().unwrap(),"65");
        state.end_update(update);
        let next=state.begin_update().unwrap();
        assert_ne!(update,next);
        state.end_update(update);assert!(state.begin_update().is_none());
        state.end_update(next);assert!(state.begin_update().is_some());
    }
}
