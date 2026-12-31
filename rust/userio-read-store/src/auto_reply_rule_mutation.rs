//! Existing personal auto-reply settings mutations only. Actual provider
//! reply capability and owner identity are checked; no provider dispatch,
//! queue claim, approval, or delivery state is produced by editing a rule.
use crate::{auto_reply_schema::validate_auto_reply_schema,AdmittedOwner};
use ring::rand::{SecureRandom,SystemRandom};
use rusqlite::{params,Connection,OptionalExtension,Transaction};
use serde_json::{json,Value};

#[derive(Debug)]
pub(crate) enum MutationError{Invalid(&'static str),Missing(&'static str),Readback,Storage(rusqlite::Error)}
impl From<rusqlite::Error> for MutationError{fn from(e:rusqlite::Error)->Self{Self::Storage(e)}}
#[derive(Clone,PartialEq)]
struct Rule {
    owner:String,id:String,conversation:String,kind:String,pattern:String,flags:String,reply:String,
    enabled:i64,opt_in:i64,position:i64,created:f64,updated:f64,
}
impl Rule{
    fn public(&self)->Value{json!({"id":self.id,"conversation_id":self.conversation,"match_type":self.kind,
        "pattern":self.pattern,"flags":self.flags,"reply_text":self.reply,"position":self.position,
        "enabled":self.enabled!=0,"chatgpt_opt_in":self.opt_in!=0})}
}
fn rows(db:&Connection,user:&str)->Result<Vec<Rule>,MutationError>{
    validate_auto_reply_schema(db).map_err(|_|MutationError::Readback)?;
    let mut statement=db.prepare("SELECT user_id,id,conversation_id,match_type,pattern,flags,reply_text,enabled,chatgpt_opt_in,position,created_at,updated_at FROM main.auto_reply_rules WHERE user_id=?1 COLLATE BINARY ORDER BY position,id")?;
    let result=statement.query_map([user],|r|Ok(Rule{
        owner:r.get(0)?,id:r.get(1)?,conversation:r.get(2)?,kind:r.get(3)?,pattern:r.get(4)?,flags:r.get(5)?,reply:r.get(6)?,
        enabled:r.get(7)?,opt_in:r.get(8)?,position:r.get(9)?,created:r.get(10)?,updated:r.get(11)?,
    }))?.collect::<Result<Vec<_>,_>>()?;
    if result.iter().any(|r|r.owner!=user||!r.created.is_finite()||!r.updated.is_finite()){return Err(MutationError::Readback);}
    Ok(result)
}
fn python_trim(s:&str)->&str{s.trim_matches(|c:char|c.is_whitespace()||matches!(c,'\u{001c}'..='\u{001f}'))}
fn boolean(value:&Value,key:&str,default:bool,error:&'static str)->Result<bool,MutationError>{
    match value.get(key){None=>Ok(default),Some(v)=>v.as_bool().ok_or(MutationError::Invalid(error))}
}
struct Fields{kind:String,pattern:String,flags:String,reply:String,enabled:bool,opt_in:bool}
fn fields(value:&Value)->Result<Fields,MutationError>{
    use MutationError::Invalid;
    let opt_in=boolean(value,"chatgpt_opt_in",false,"chatgpt_opt_in_must_be_boolean")?;
    let kind=value["match_type"].as_str().filter(|v|matches!(*v,"keyword"|"regex")).ok_or(Invalid("match_type_must_be_keyword_or_regex"))?;
    let pattern=value["pattern"].as_str().filter(|s|!python_trim(s).is_empty()&&(1..=256).contains(&s.chars().count())).ok_or(Invalid("pattern_required_max_256"))?;
    let reply=value["reply_text"].as_str().map(python_trim).filter(|s|(1..=2000).contains(&s.chars().count())).ok_or(Invalid("reply_text_required_max_2000"))?;
    let flags=match value.get("flags"){None=>"i",Some(v)=>v.as_str().ok_or(Invalid("invalid_regex_flags"))?};
    let mut seen=std::collections::BTreeSet::new();
    if flags.len()>3||flags.chars().any(|c|!matches!(c,'i'|'m'|'s')||!seen.insert(c)){return Err(Invalid("invalid_regex_flags"));}
    let enabled=boolean(value,"enabled",false,"enabled_must_be_boolean")?;
    // The existing legacy branch refuses if the safe regex backend is absent.
    // Native has no Python-regex-compatible bounded compiler here; never store
    // a newly unvalidated expression or pretend it was checked.
    if kind=="regex"{return Err(Invalid("safe_regex_backend_unavailable"));}
    Ok(Fields{kind:kind.into(),pattern:pattern.into(),flags:flags.into(),reply:reply.into(),enabled,opt_in})
}
fn owned_conversation(db:&Connection,user:&str,cid:&str,opt_in:bool)->Result<String,MutationError>{
    use MutationError::{Invalid,Missing};
    if !(1..=128).contains(&cid.chars().count()){return Err(Invalid("invalid_conversation_id"));}
    let row:Option<(String,String)>=db.query_row("SELECT COALESCE(source,''),COALESCE(account_ref,'') FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",params![user,cid],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let Some((source,account))=row else{return Err(Missing("conversation_not_found"))};
    if source=="diagnostic"{return Err(Invalid("auto_replies_not_supported_for_source"));}
    if source.starts_with("chatgpt")&&!opt_in{return Err(Invalid("chatgpt_requires_explicit_opt_in"));}
    if account.is_empty(){return Err(Invalid("conversation_requires_owned_account"));}
    let supported:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY AND enabled!=0 AND can_reply!=0)",params![user,account],|r|r.get(0))?;
    if !supported{return Err(Invalid("account_not_owned_or_reply_disabled"));}
    Ok(source)
}
fn conversation(db:&Connection,user:&str,cid:&str,enabled:bool,opt_in:bool)->Result<(),MutationError>{
    let source=owned_conversation(db,user,cid,opt_in||!enabled)?;
    if source.starts_with("chatgpt")&&enabled{return Err(MutationError::Invalid("chatgpt_verified_ingress_unavailable"));}
    Ok(())
}
fn generated_id()->Result<String,MutationError>{
    let mut bytes=[0u8;16];SystemRandom::new().fill(&mut bytes).map_err(|_|MutationError::Readback)?;
    bytes[6]=(bytes[6]&15)|64;bytes[8]=(bytes[8]&63)|128;
    let mut id=String::from("ar_");for b in bytes{use std::fmt::Write;write!(&mut id,"{b:02x}").map_err(|_|MutationError::Readback)?;}
    Ok(id)
}
fn insert(db:&Connection,r:&Rule)->Result<(),MutationError>{
    if db.execute(include_str!("auto_reply_rule_insert.sql"),params![r.owner,r.id,r.conversation,r.kind,r.pattern,r.flags,r.reply,r.enabled,r.opt_in,r.position,r.created,r.updated])?!=1{return Err(MutationError::Readback);}
    Ok(())
}
fn update(db:&Connection,old:&Rule,new:&Rule)->Result<(),MutationError>{
    if old.owner!=new.owner||old.id!=new.id||old.created!=new.created{return Err(MutationError::Readback);}
    if db.execute(include_str!("auto_reply_rule_update.sql"),params![new.conversation,new.kind,new.pattern,new.flags,new.reply,new.enabled,new.opt_in,new.position,new.updated,
        old.owner,old.id,old.conversation,old.kind,old.pattern,old.flags,old.reply,old.enabled,old.opt_in,old.position,old.created,old.updated])?!=1{return Err(MutationError::Readback);}
    Ok(())
}
fn delete(db:&Connection,old:&Rule)->Result<(),MutationError>{
    if db.execute(include_str!("auto_reply_rule_delete.sql"),params![old.owner,old.id,old.conversation,old.kind,old.pattern,old.flags,old.reply,old.enabled,old.opt_in,old.position,old.created,old.updated])?!=1{return Err(MutationError::Readback);}
    Ok(())
}
fn apply_fields(row:&mut Rule,cid:&str,fields:Fields,now:f64){
    row.conversation=cid.into();row.kind=fields.kind;row.pattern=fields.pattern;row.flags=fields.flags;row.reply=fields.reply;
    row.enabled=fields.enabled as i64;row.opt_in=fields.opt_in as i64;row.updated=now;
}
pub(crate) struct StagedAutoReplyMutation{writer:usize,reader:usize,user:String,expected:Vec<Rule>,response:Value}
pub(crate) fn stage_auto_reply_mutation(tx:&Transaction<'_>,reader:&Connection,owner:&AdmittedOwner<'_>,payload:&Value,now:f64)->Result<StagedAutoReplyMutation,MutationError>{
    use MutationError::{Invalid,Missing,Readback};
    if tx.is_autocommit()||!reader.is_autocommit()||!reader.is_readonly("main")?||!now.is_finite(){return Err(Readback);}
    if !payload.is_object(){return Err(Invalid("invalid_rule"));}
    let user=owner.user_id();let mut expected=rows(tx,user)?;
    let action=payload["action"].as_str().ok_or(Invalid("invalid_action"))?;
    let id=payload["id"].as_str().unwrap_or("");
    let find=|rules:&[Rule]|rules.iter().position(|r|r.id==id).ok_or(Missing("rule_not_found"));
    let response=match action{
        "create"=>{
            let fields=fields(payload)?;let cid=payload["conversation_id"].as_str().unwrap_or("");
            conversation(tx,user,cid,fields.enabled,fields.opt_in)?;
            if expected.len()>=100{return Err(Invalid("max_100_rules"));}
            let position=expected.iter().map(|r|r.position).max().unwrap_or(0).checked_add(1).ok_or(Readback)?;
            let mut row=Rule{owner:user.into(),id:generated_id()?,conversation:String::new(),kind:String::new(),pattern:String::new(),flags:String::new(),reply:String::new(),enabled:0,opt_in:0,position,created:now,updated:now};
            apply_fields(&mut row,cid,fields,now);insert(tx,&row)?;
            let response=json!({"rule":row.public()});expected.push(row);response
        }
        "update"=>{
            let index=find(&expected)?;let fields=fields(payload)?;let cid=payload["conversation_id"].as_str().unwrap_or("");
            conversation(tx,user,cid,fields.enabled,fields.opt_in)?;
            let old=expected[index].clone();apply_fields(&mut expected[index],cid,fields,now);update(tx,&old,&expected[index])?;
            json!({"rule":expected[index].public()})
        }
        "toggle"=>{
            let enabled=payload["enabled"].as_bool().ok_or(Invalid("enabled_must_be_boolean"))?;
            let index=find(&expected)?;let old=expected[index].clone();
            conversation(tx,user,&old.conversation,enabled,old.opt_in!=0)?;
            expected[index].enabled=enabled as i64;expected[index].updated=now;
            update(tx,&old,&expected[index])?;json!({"rule":expected[index].public()})
        }
        "delete"=>{
            let index=find(&expected)?;let old=expected.remove(index);delete(tx,&old)?;
            for (index,row) in expected.iter_mut().enumerate(){let old=row.clone();row.position=(index+1) as i64;update(tx,&old,row)?;}
            json!({"deleted":true})
        }
        "move"=>{
            let direction=payload["direction"].as_str().filter(|d|matches!(*d,"up"|"down")).ok_or(Invalid("direction_must_be_up_or_down"))?;
            let index=find(&expected)?;
            let adjacent=if direction=="up"{index.checked_sub(1)}else{index.checked_add(1).filter(|n|*n<expected.len())};
            if let Some(adjacent)=adjacent{
                expected.swap(index,adjacent);
                for (index,row) in expected.iter_mut().enumerate(){let old=row.clone();row.position=(index+1) as i64;row.updated=now;update(tx,&old,row)?;}
            }
            json!({"rules":expected.iter().map(Rule::public).collect::<Vec<_>>()})
        }
        _=>return Err(Invalid("invalid_action")),
    };
    expected.sort_by(|a,b|a.position.cmp(&b.position).then_with(||a.id.cmp(&b.id)));
    if rows(tx,user)?!=expected{return Err(Readback);}
    Ok(StagedAutoReplyMutation{writer:&**tx as *const Connection as usize,reader:reader as *const Connection as usize,user:user.into(),expected,response})
}
impl StagedAutoReplyMutation{
    pub(crate) fn verify_committed(self,writer:&Connection,reader:&Connection,owner:&AdmittedOwner<'_>)->Result<Value,MutationError>{
        if self.user!=owner.user_id()||writer as *const Connection as usize!=self.writer||reader as *const Connection as usize!=self.reader||!writer.is_autocommit()||!reader.is_autocommit(){return Err(MutationError::Readback);}
        for db in [writer,reader]{
            let snapshot=db.unchecked_transaction()?;
            if rows(&snapshot,&self.user)?!=self.expected{return Err(MutationError::Readback);}
            snapshot.commit()?;
        }
        Ok(self.response)
    }
}


/// Actual existing personal preview is strictly read-only; a match is not a
/// send proposal, claim or proof of a currently bound background sender.
pub(crate) fn preview_auto_reply_rules(snapshot:&Transaction<'_>,owner:&AdmittedOwner<'_>,payload:&Value)->Result<Value,MutationError>{
    use MutationError::{Invalid,Readback};
    if snapshot.is_autocommit(){return Err(Readback);}
    let sample=payload["sample_text"].as_str().filter(|s|s.chars().count()<=4096).ok_or(Invalid("sample_text_must_be_string_max_4096"))?;
    let cid=payload["conversation_id"].as_str().unwrap_or("");
    let user=owner.user_id();
    let source=owned_conversation(snapshot,user,cid,true)?;
    let mut matched:Option<(Option<String>,String)>=None;
    if let Some(proposed)=payload.get("rule"){
        if !proposed.is_object(){return Err(Invalid("invalid_rule"));}
        let fields=fields(proposed)?;
        owned_conversation(snapshot,user,cid,fields.opt_in)?;
        if fields.enabled&&userio_core::auto_reply_keyword::keyword_matches(&fields.pattern,sample,fields.flags.contains('i')){
            matched=Some((None,fields.reply));
        }
    }else{
        for rule in rows(snapshot,user)?.into_iter().filter(|r|r.enabled!=0&&r.conversation==cid){
            if source.starts_with("chatgpt")&&rule.opt_in==0{continue;}
            if rule.kind=="regex"{return Err(Invalid("safe_regex_backend_unavailable"));}
            if rule.kind!="keyword"{return Err(Invalid("match_type_must_be_keyword_or_regex"));}
            if userio_core::auto_reply_keyword::keyword_matches(&rule.pattern,sample,rule.flags.contains('i')){
                matched=Some((Some(rule.id),rule.reply));break;
            }
        }
    }
    // The preview value must not advertise live availability when the
    // actual native background sender is still unbound (including MAX).
    Ok(match matched{
        Some((id,reply))=>json!({"matched":true,"rule_id":id,"reply_text":reply,"live_send_available":false}),
        None=>json!({"matched":false,"rule_id":null,"reply_text":null,"live_send_available":false}),
    })
}

#[cfg(test)]
mod tests{
    use super::*;
    use rusqlite::{OpenFlags,TransactionBehavior};
    use std::{fs,path::PathBuf,sync::atomic::{AtomicU64,Ordering}};
    struct Fixture(PathBuf);
    impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
    #[test]
    fn actual_personal_keyword_rule_cas_and_delivery_history_preservation(){
        static N:AtomicU64=AtomicU64::new(0);
        let fixture=Fixture(std::env::temp_dir().join(format!("userio-auto-rule-fixture-{}-{}",std::process::id(),N.fetch_add(1,Ordering::Relaxed))));
        fs::create_dir(&fixture.0).unwrap();
        let path=fixture.0.join("fixture.sqlite");
        let mut writer=Connection::open(&path).unwrap();
        let tx=writer.transaction().unwrap();
        crate::auto_reply_schema::stage_auto_reply_schema(&tx).unwrap();
        tx.execute_batch("CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,route_id TEXT,PRIMARY KEY(user_id,id));CREATE TABLE provider_accounts(user_id TEXT,id TEXT,enabled INTEGER,can_reply INTEGER,PRIMARY KEY(user_id,id));INSERT INTO conversations VALUES('owner','c','max','max:10','route'),('owner','disabled','max','max:11','route'),('owner','chatgpt','chatgpt:web','chatgpt:1','route'),('foreign','outside','max','max:10','route');INSERT INTO provider_accounts VALUES('owner','max:10',1,1),('owner','max:11',1,0),('owner','chatgpt:1',1,1),('foreign','max:10',1,1);INSERT INTO auto_reply_deliveries VALUES('owner','max','max:10','m','c','old-rule','request','','unknown',1,1);INSERT INTO auto_reply_rules VALUES('foreign','ar_foreign','outside','keyword','other','','private',1,0,9,1,1)").unwrap();
        tx.commit().unwrap();
        let reader=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let owner=AdmittedOwner::from_admission("owner").unwrap();
        {
            let snapshot=reader.unchecked_transaction().unwrap();
            let preview=preview_auto_reply_rules(&snapshot,&owner,&json!({"conversation_id":"c","sample_text":"привет","rule":{"match_type":"keyword","pattern":"ПРИВЕТ","flags":"i","reply_text":" preview ","enabled":true}})).unwrap();
            assert_eq!(preview,json!({"matched":true,"rule_id":null,"reply_text":"preview","live_send_available":false}));
            let chatgpt=preview_auto_reply_rules(&snapshot,&owner,&json!({"conversation_id":"chatgpt","sample_text":"STRASSE","rule":{"match_type":"keyword","pattern":"Straße","flags":"i","reply_text":"preview","enabled":true,"chatgpt_opt_in":true}})).unwrap();
            assert_eq!(chatgpt["matched"],true);assert_eq!(chatgpt["live_send_available"],false);
            assert!(matches!(preview_auto_reply_rules(&snapshot,&owner,&json!({"conversation_id":"c","sample_text":"hello","rule":{"match_type":"regex","pattern":"hello","reply_text":"preview","enabled":true}})),Err(MutationError::Invalid("safe_regex_backend_unavailable"))));
            assert_eq!(snapshot.query_row("SELECT COUNT(*) FROM auto_reply_rules WHERE user_id='owner'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
            snapshot.commit().unwrap();
        }
        fn apply(writer:&mut Connection,reader:&Connection,owner:&AdmittedOwner<'_>,value:Value,now:f64)->Result<Value,MutationError>{
            let tx=writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let staged=stage_auto_reply_mutation(&tx,reader,owner,&value,now)?;
            tx.commit()?;staged.verify_committed(writer,reader,owner)
        }
        let create=|cid:&str,kind:&str|json!({"action":"create","conversation_id":cid,"match_type":kind,"pattern":"hello","reply_text":" reply ","enabled":true});
        let first=apply(&mut writer,&reader,&owner,create("c","keyword"),10.).unwrap();
        let id=first["rule"]["id"].as_str().unwrap();
        assert!(id.starts_with("ar_")&&id.len()==35);
        assert_eq!(first["rule"]["reply_text"],"reply");
        let second=apply(&mut writer,&reader,&owner,create("c","keyword"),11.).unwrap();
        let second_id=second["rule"]["id"].as_str().unwrap();
        {
            let snapshot=reader.unchecked_transaction().unwrap();
            let preview=preview_auto_reply_rules(&snapshot,&owner,&json!({"conversation_id":"c","sample_text":"HELLO"})).unwrap();
            assert_eq!(preview["rule_id"],id);assert_eq!(preview["reply_text"],"reply");
            snapshot.commit().unwrap();
        }
        let changed=apply(&mut writer,&reader,&owner,json!({"action":"update","id":id,"conversation_id":"c","match_type":"keyword","pattern":"new","reply_text":"later","enabled":false}),12.).unwrap();
        assert_eq!(changed["rule"]["enabled"],false);
        apply(&mut writer,&reader,&owner,json!({"action":"toggle","id":id,"enabled":true}),13.).unwrap();
        let moved=apply(&mut writer,&reader,&owner,json!({"action":"move","id":id,"direction":"down"}),14.).unwrap();
        assert_eq!(moved["rules"][0]["id"],second_id);
        for (request,error) in [(create("disabled","keyword"),"account_not_owned_or_reply_disabled"),(create("chatgpt","keyword"),"chatgpt_requires_explicit_opt_in"),(create("c","regex"),"safe_regex_backend_unavailable")]{
            assert!(matches!(apply(&mut writer,&reader,&owner,request,15.),Err(MutationError::Invalid(reason)) if reason==error));
        }
        assert!(matches!(apply(&mut writer,&reader,&owner,json!({"action":"delete","id":"ar_foreign"}),16.),Err(MutationError::Missing("rule_not_found"))));
        let deleted=apply(&mut writer,&reader,&owner,json!({"action":"delete","id":id}),17.).unwrap();
        assert_eq!(deleted,json!({"deleted":true}));
        assert_eq!(reader.query_row("SELECT position FROM auto_reply_rules WHERE user_id='owner'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(reader.query_row("SELECT state FROM auto_reply_deliveries",[],|r|r.get::<_,String>(0)).unwrap(),"unknown");
        assert_eq!(reader.query_row("SELECT reply_text FROM auto_reply_rules WHERE user_id='foreign'",[],|r|r.get::<_,String>(0)).unwrap(),"private");
    }
}
