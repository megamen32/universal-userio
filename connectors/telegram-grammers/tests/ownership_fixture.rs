use grammers_session::{Session,SessionData,storages::SqliteSession,types::PeerInfo};
use sha2::{Digest,Sha256};
use std::io::{self,BufRead,Write};
use std::os::unix::fs::PermissionsExt;
use userio_telegram_grammers::native::PreparedClient;

fn main() {
    let root=std::path::PathBuf::from(std::env::args_os().nth(1).unwrap());
    let digest=Sha256::digest(b"telegram:123").iter().map(|b| format!("{b:02x}")).collect::<String>();
    let path=root.join(format!("confirmed-{digest}.sqlite"));
    let runtime=tokio::runtime::Builder::new_current_thread().build().unwrap();
    runtime.block_on(async {
        let session=SqliteSession::open(&path).await.unwrap();
        let data=SessionData::default();
        let mut dc=data.dc_options.get(&data.home_dc).unwrap().clone();
        dc.auth_key=Some([42;256]);
        session.set_home_dc_id(data.home_dc).await.unwrap();
        session.set_dc_option(&dc).await.unwrap();
        session.cache_peer(PeerInfo::User { id:123,auth:None,bot:Some(false),is_self:Some(true) }).await.unwrap();
        drop(session);
        std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
        let profile=opentele2_core::api::ApiProfile { api_id:1,api_hash:"synthetic".into(),device_model:"test".into(),system_version:"test".into(),app_version:"test".into(),lang_code:"en".into(),system_lang_code:"en".into(),lang_pack:String::new() };
        let runner=PreparedClient::resume(&profile,&root,"telegram:123",&path).await.unwrap().start();
        println!("owned"); io::stdout().flush().unwrap();
        io::stdin().lock().read_line(&mut String::new()).unwrap();
        runner.shutdown().await.unwrap();
        let _again=PreparedClient::resume(&profile,&root,"telegram:123",&path).await.unwrap();
    });
}
