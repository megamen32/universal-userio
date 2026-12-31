//! Actual eight-key context settings update and existing owner-only summary
//! maintenance. No model invocation, cache body response, or arbitrary key.
use super::{read_owner_context_policy,project_context_policy};
use crate::{AdmittedOwner,summary_retention_private_plan::{cache_channel,python_strip_lower},
    ordinary_base_order_observation::postbase::summary_maintenance_effect::{stage_selected_summary_maintenance_receipt,SelectedSummaryReceipt}};
use rusqlite::{params,Connection,Transaction};
use serde::de::{self,IgnoredAny,MapAccess,SeqAccess,Visitor};
use serde_json::Value;
use std::{collections::BTreeMap,fmt};

#[derive(Debug)]
pub(crate) enum ContextMutationError{Invalid(String),Unavailable,Storage(rusqlite::Error)}
impl From<rusqlite::Error> for ContextMutationError{fn from(e:rusqlite::Error)->Self{Self::Storage(e)}}
fn invalid(reason:impl Into<String>)->ContextMutationError{ContextMutationError::Invalid(reason.into())}

const NUMERIC:[(&str,&str,u64,u64);6]=[
    ("message_count","context_message_count",0,20),
    ("max_message_count","context_max_message_count",1,1000),
    ("token_budget","context_token_budget",0,8000),
    ("max_token_budget","context_max_token_budget",64,100000),
    ("summary_token_budget","summary_token_budget",64,4096),
    ("summary_retention_days","summary_retention_days",0,3650),
];
const FLAGS:[(&str,&str);2]=[("cache_channels","summary_cache_channels"),("cache_conversation_kinds","summary_cache_conversation_kinds")];

// Python dict keeps the first position of a duplicate raw key and replaces
// its value. Preserve that input ordering through channel normalization;
// distinct aliases may intentionally normalize to the same stored channel.
enum FlagInput{Invalid,Entries(Vec<(String,Value)>)}
impl<'de> serde::Deserialize<'de> for FlagInput {
    fn deserialize<D:serde::Deserializer<'de>>(d:D)->Result<Self,D::Error>{
        struct Ordered;
        impl<'de> Visitor<'de> for Ordered{
            type Value=FlagInput;
            fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{f.write_str("context flag object")}
            fn visit_map<A:MapAccess<'de>>(self,mut map:A)->Result<Self::Value,A::Error>{
                let mut entries:Vec<(String,Value)>=Vec::new();
                while let Some((key,value))=map.next_entry::<String,Value>()?{
                    if let Some((_,old))=entries.iter_mut().find(|(k,_)|k==&key){*old=value;}else{entries.push((key,value));}
                }
                Ok(FlagInput::Entries(entries))
            }
            fn visit_bool<E:de::Error>(self,_:bool)->Result<Self::Value,E>{Ok(FlagInput::Invalid)}
            fn visit_i64<E:de::Error>(self,_:i64)->Result<Self::Value,E>{Ok(FlagInput::Invalid)}
            fn visit_u64<E:de::Error>(self,_:u64)->Result<Self::Value,E>{Ok(FlagInput::Invalid)}
            fn visit_f64<E:de::Error>(self,_:f64)->Result<Self::Value,E>{Ok(FlagInput::Invalid)}
            fn visit_str<E:de::Error>(self,_:&str)->Result<Self::Value,E>{Ok(FlagInput::Invalid)}
            fn visit_seq<A:SeqAccess<'de>>(self,mut seq:A)->Result<Self::Value,A::Error>{
                while seq.next_element::<IgnoredAny>()?.is_some(){}
                Ok(FlagInput::Invalid)
            }
        }
        d.deserialize_any(Ordered)
    }
}
#[derive(Default)]
struct Input{numeric:BTreeMap<String,Value>,channels:Option<FlagInput>,kinds:Option<FlagInput>}
impl<'de> serde::Deserialize<'de> for Input{
    fn deserialize<D:serde::Deserializer<'de>>(d:D)->Result<Self,D::Error>{
        struct Fields;
        impl<'de> Visitor<'de> for Fields{
            type Value=Input;
            fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{f.write_str("context preference object")}
            fn visit_map<A:MapAccess<'de>>(self,mut map:A)->Result<Self::Value,A::Error>{
                let mut result=Input::default();
                while let Some(key)=map.next_key::<String>()?{
                    match key.as_str(){
                        "cache_channels"=>result.channels=map.next_value()?,
                        "cache_conversation_kinds"=>result.kinds=map.next_value()?,
                        k if NUMERIC.iter().any(|(name,_,_,_)|*name==k)=>{result.numeric.insert(key,map.next_value()?);}
                        _=>{map.next_value::<IgnoredAny>()?;}
                    }
                }
                Ok(result)
            }
        }
        d.deserialize_map(Fields)
    }
}
fn validated_flags(name:&str,value:Option<FlagInput>,current:&Value,channels:bool)->Result<BTreeMap<String,bool>,ContextMutationError>{
    let Some(value)=value else{
        return current.as_object().ok_or(ContextMutationError::Unavailable)?.iter()
            .map(|(k,v)|Ok((k.clone(),v.as_bool().ok_or(ContextMutationError::Unavailable)?))).collect();
    };
    let FlagInput::Entries(entries)=value else{return Err(invalid(format!("{name} must be an object with at most 64 entries")))};
    if entries.len()>64{return Err(invalid(format!("{name} must be an object with at most 64 entries")));}
    let mut result=BTreeMap::new();
    for (raw,value) in entries{
        let key=if channels{cache_channel(&raw)}else{python_strip_lower(&raw)};
        let Some(enabled)=value.as_bool() else{return Err(invalid(format!("{name} must contain safe boolean entries")))};
        if key.is_empty()||key.len()>64||!key.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_.:-".contains(&b)){
            return Err(invalid(format!("{name} must contain safe boolean entries")));
        }
        result.insert(key,enabled);
    }
    Ok(result)
}
fn normalize(input:Input,current:&Value)->Result<BTreeMap<String,String>,ContextMutationError>{
    let mut result=BTreeMap::new();let mut numbers=BTreeMap::new();
    for (name,key,min,max) in NUMERIC{
        let chosen=input.numeric.get(name).filter(|v|!v.is_null()).unwrap_or(&current[name]);
        let Some(value)=chosen.as_u64().filter(|v|(*v>=min)&&(*v<=max))else{
            return Err(invalid(format!("{name} must be between {min} and {max}")));
        };
        result.insert(key.to_owned(),value.to_string());numbers.insert(name,value);
    }
    if numbers["max_message_count"]<numbers["message_count"]{return Err(invalid("max_message_count must be at least message_count"));}
    if numbers["max_token_budget"]<numbers["token_budget"]{return Err(invalid("max_token_budget must be at least token_budget"));}
    let channels=validated_flags(FLAGS[0].0,input.channels,&current[FLAGS[0].0],true)?;
    let kinds=validated_flags(FLAGS[1].0,input.kinds,&current[FLAGS[1].0],false)?;
    for (key,value) in [(FLAGS[0].1,channels),(FLAGS[1].1,kinds)]{
        result.insert(key.to_owned(),serde_json::to_string(&value).map_err(|_|ContextMutationError::Unavailable)?);
    }
    Ok(result)
}
type Rows=BTreeMap<String,(String,f64)>;
fn stored(db:&Connection,owner:&AdmittedOwner<'_>)->Result<Rows,ContextMutationError>{
    let mut stmt=db.prepare("SELECT key,value,updated_at FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY
        AND key IN ('context_message_count','context_max_message_count','context_token_budget','context_max_token_budget',
        'summary_token_budget','summary_retention_days','summary_cache_channels','summary_cache_conversation_kinds')")?;
    let list=stmt.query_map([owner.user_id()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,f64>(2)?)))?;
    let mut rows=BTreeMap::new();
    for row in list{let(k,v,t)=row?;if !t.is_finite()||rows.insert(k,(v,t)).is_some(){return Err(ContextMutationError::Unavailable);}}
    Ok(rows)
}
pub(crate) struct StagedContextPreferences{
    user:String,rows:Rows,body:Value,summary:SelectedSummaryReceipt,writer:usize,reader:usize,
}
impl StagedContextPreferences{
    fn verify(&self,tx:&Transaction<'_>,owner:&AdmittedOwner<'_>)->Result<(),ContextMutationError>{
        if self.user!=owner.user_id()||stored(tx,owner)?!=self.rows||
            read_owner_context_policy(tx,owner).map_err(|_|ContextMutationError::Unavailable)?!=self.body{
            return Err(ContextMutationError::Unavailable);
        }
        self.summary.verify_snapshot(tx,owner).map_err(|_|ContextMutationError::Unavailable)
    }
    pub(crate) fn verify_committed(self,writer:&Connection,reader:&Connection,owner:&AdmittedOwner<'_>)->Result<Value,ContextMutationError>{
        if !writer.is_autocommit()||!reader.is_autocommit()||self.writer!=writer as *const Connection as usize||
            self.reader!=reader as *const Connection as usize{return Err(ContextMutationError::Unavailable);}
        let w=writer.unchecked_transaction()?;self.verify(&w,owner)?;w.commit()?;
        let r=reader.unchecked_transaction()?;self.verify(&r,owner)?;r.commit()?;
        Ok(self.body)
    }
}
pub(crate) fn stage_context_preferences(tx:&Transaction<'_>,reader:&Connection,owner:&AdmittedOwner<'_>,raw:&[u8],now:f64)->Result<StagedContextPreferences,ContextMutationError>{
    if tx.is_autocommit()||!now.is_finite(){return Err(ContextMutationError::Unavailable);}
    let input:Input=serde_json::from_slice(raw).map_err(|_|invalid("invalid JSON"))?;
    let current=read_owner_context_policy(tx,owner).map_err(|_|ContextMutationError::Unavailable)?;
    let before=stored(tx,owner)?;
    let values=normalize(input,&current)?;
    let expected_body=project_context_policy(&values).map_err(|_|ContextMutationError::Unavailable)?;
    let mut expected=Rows::new();
    for (key,value) in values{
        let changed=if let Some((old,old_at))=before.get(&key){
            tx.execute("UPDATE main.user_preferences SET value=?1,updated_at=?2 WHERE user_id=?3 COLLATE BINARY AND key=?4 COLLATE BINARY AND value=?5 AND updated_at=?6",
                params![value,now,owner.user_id(),key,old,old_at])?
        }else{
            tx.execute("INSERT INTO main.user_preferences(user_id,key,value,updated_at) VALUES(?1,?2,?3,?4)",
                params![owner.user_id(),key,value,now])?
        };
        if changed!=1{return Err(ContextMutationError::Unavailable);}
        expected.insert(key,(value,now));
    }
    if stored(tx,owner)?!=expected||read_owner_context_policy(tx,owner).map_err(|_|ContextMutationError::Unavailable)?!=expected_body{
        return Err(ContextMutationError::Unavailable);
    }
    let summary=stage_selected_summary_maintenance_receipt(tx,owner,now).map_err(|_|ContextMutationError::Unavailable)?;
    let staged=StagedContextPreferences{user:owner.user_id().to_owned(),rows:expected,body:expected_body,summary,
        writer:&**tx as *const Connection as usize,reader:reader as *const Connection as usize};
    staged.verify(tx,owner)?;
    Ok(staged)
}
#[cfg(test)]
#[path="context_preference_mutation_tests.rs"]
mod tests;
