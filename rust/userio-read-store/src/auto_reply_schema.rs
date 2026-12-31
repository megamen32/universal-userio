//! Existing service constructor auto-reply rules and delivery ledger schema.
//! The personal GET observes only this owner's stored rules, not delivery
//! credentials or a claim. No rule execution, sender or new authority.
use crate::AdmittedOwner;
use rusqlite::{Connection,OptionalExtension,Transaction};
use serde_json::{json,Value};

#[derive(Debug)]
pub(crate) enum AutoReplySchemaError{Storage(rusqlite::Error),Incompatible}
impl From<rusqlite::Error> for AutoReplySchemaError{fn from(e:rusqlite::Error)->Self{Self::Storage(e)}}
const AUTO_REPLY_SCHEMA:&str=include_str!("auto_reply_schema.sql");
fn normalized(sql:&str)->String{
    sql.replace("IF NOT EXISTS main.","").replace("IF NOT EXISTS ","")
        .chars().filter(|ch|!ch.is_ascii_whitespace()).collect::<String>().to_ascii_lowercase()
}
pub(crate) fn validate_auto_reply_schema(db:&Connection)->Result<(),AutoReplySchemaError>{
    let objects=[("table","auto_reply_rules","auto_reply_rules"),("index","idx_auto_reply_rule_order","auto_reply_rules"),("table","auto_reply_deliveries","auto_reply_deliveries")];
    let expected:Vec<_>=AUTO_REPLY_SCHEMA.split(';').map(str::trim).filter(|s|!s.is_empty()).collect();
    if expected.len()!=objects.len(){return Err(AutoReplySchemaError::Incompatible);}
    for ((kind,name,table),ddl) in objects.into_iter().zip(expected){
        let actual:Option<(String,String,Option<String>)>=db.query_row("SELECT type,tbl_name,sql FROM main.sqlite_schema WHERE name=?1 COLLATE BINARY",[name],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        let Some((actual_kind,actual_table,Some(sql)))=actual else{return Err(AutoReplySchemaError::Incompatible)};
        if actual_kind!=kind||actual_table!=table||normalized(&sql)!=normalized(ddl){return Err(AutoReplySchemaError::Incompatible);}
    }
    Ok(())
}
/// Exact existing service initialization on the actual isolated stage caller.
/// Do not rewrite or claim any existing rule/delivery row.
pub(crate) fn stage_auto_reply_schema(tx:&Transaction<'_>)->Result<(),AutoReplySchemaError>{
    if tx.is_autocommit(){return Err(AutoReplySchemaError::Incompatible);}
    tx.execute_batch(AUTO_REPLY_SCHEMA)?;
    validate_auto_reply_schema(tx)
}
/// Actual existing personal login GET route. Legacy rules list does not
/// require the user's resource read capability; caller has verified the
/// personal direct principal, and no configured service may call this.
pub(crate) fn auto_reply_rules_in_snapshot(snapshot:&Transaction<'_>,owner:&AdmittedOwner<'_>)->Result<Value,AutoReplySchemaError>{
    if snapshot.is_autocommit(){return Err(AutoReplySchemaError::Incompatible);}
    validate_auto_reply_schema(snapshot)?;
    let mut statement=snapshot.prepare(include_str!("auto_reply_rules_read.sql"))?;
    let rules=statement.query_map([owner.user_id()],|r|Ok(json!({
        "id":r.get::<_,String>(0)?,"conversation_id":r.get::<_,String>(1)?,
        "match_type":r.get::<_,String>(2)?,"pattern":r.get::<_,String>(3)?,
        "flags":r.get::<_,String>(4)?,"reply_text":r.get::<_,String>(5)?,
        "position":r.get::<_,i64>(6)?,"enabled":r.get::<_,i64>(7)?!=0,
        "chatgpt_opt_in":r.get::<_,i64>(8)?!=0,
    })))?.collect::<Result<Vec<_>,_>>()?;
    // The native runtime has no registered trusted ordinary ChatGPT ingress
    // producer. No user preference or rule opt-in may fabricate that fact.
    Ok(json!({"rules":rules,"capabilities":{"chatgpt_live":false}}))
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn exact_schema_replay_and_personal_order_no_delivery_mutation(){
        let mut db=Connection::open_in_memory().unwrap();
        let tx=db.transaction().unwrap();
        stage_auto_reply_schema(&tx).unwrap();
        tx.execute_batch("INSERT INTO auto_reply_rules VALUES('owner','b','c','keyword','hello','','reply',1,0,2,1,1),('owner','a','c','regex','x','','reply2',0,1,1,1,1),('foreign','a','c','keyword','other','','private',1,0,1,1,1);INSERT INTO auto_reply_deliveries VALUES('owner','max','max:10','m','c','b','req','','unknown',1,1)").unwrap();
        stage_auto_reply_schema(&tx).unwrap();
        let owner=AdmittedOwner::from_admission("owner").unwrap();
        let value=auto_reply_rules_in_snapshot(&tx,&owner).unwrap();
        assert_eq!(value["rules"].as_array().unwrap().len(),2);
        assert_eq!(value["rules"][0]["id"],"a");
        assert_eq!(value["rules"][0]["chatgpt_opt_in"],true);
        assert_eq!(value["rules"][1]["enabled"],true);
        assert_eq!(value["capabilities"]["chatgpt_live"],false);
        assert_eq!(tx.query_row("SELECT state FROM auto_reply_deliveries",[],|r|r.get::<_,String>(0)).unwrap(),"unknown");
        tx.rollback().unwrap();
    }
    #[test]
    fn incompatible_existing_schema_refuses_stage_without_replacing_rows(){
        let mut db=Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE auto_reply_rules(id TEXT);INSERT INTO auto_reply_rules VALUES('existing')").unwrap();
        let tx=db.transaction().unwrap();
        assert!(stage_auto_reply_schema(&tx).is_err());
        tx.rollback().unwrap();
        assert_eq!(db.query_row("SELECT id FROM auto_reply_rules",[],|r|r.get::<_,String>(0)).unwrap(),"existing");
        assert_eq!(db.query_row("SELECT COUNT(*) FROM sqlite_schema WHERE name='auto_reply_deliveries'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }

}
