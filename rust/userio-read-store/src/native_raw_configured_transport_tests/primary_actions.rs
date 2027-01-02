use super::*;

#[test]
fn actual_primary_automatic_claim_read_gate_and_no_writer_refusal() {
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT OR REPLACE INTO user_preferences VALUES('fictional-other-owner','capability:read','1',0),('fictional-other-owner','capability:send','0',0),('fictional-configured-owner','capability:read','0',0),('fictional-configured-owner','capability:send','1',0);").unwrap();
    drop(db);
    let request=|args:serde_json::Value|json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.workspace.claim","arguments":args}});
    let call=request(json!({"worker_id":"worker"}));
    let before=fs::read(&path).unwrap();
    let direct=primary_request(&transport,"Authorization: Bearer fixture-primary-full\r\n",&call,true);
    assert_eq!(direct.status,503);
    assert_eq!(direct.body,json!({"error":"primary MCP writer unavailable"}));
    let configured=primary_request(&transport,&format!("Authorization: {AUTH}\r\n"),&call,true);
    assert_eq!(configured.status,200);
    assert_eq!(configured.body["result"]["structuredContent"],json!({"ok":false,"error":"read_capability_disabled"}));
    let readonly=primary_request(&transport,"Authorization: Bearer fixture-primary-readonly\r\n",&call,false);
    assert!(matches!(readonly.status,403|503));assert!(readonly.body.get("result").is_none());
    let invalid=primary_request(&transport,"Authorization: Bearer fixture-primary-full\r\n",&request(json!({"worker_id":"worker","automatic":false})),true);
    assert_eq!(invalid.status,400);
    for name in ["userio.workspace.renew","userio.workspace.complete","userio.workspace.fail"] {
        let call=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":name,"arguments":{"event_seq":7,"worker_id":"worker","lease_token":"ucl_fixture"}}});
        let direct=primary_request(&transport,"Authorization: Bearer fixture-primary-full\r\n",&call,true);
        assert_eq!(direct.status,503);
        let configured=primary_request(&transport,&format!("Authorization: {AUTH}\r\n"),&call,true);
        assert_eq!(configured.status,200);
        assert_eq!(configured.body["result"]["structuredContent"],json!({"ok":false,"error":"read_capability_disabled"}));
        let readonly=primary_request(&transport,"Authorization: Bearer fixture-primary-readonly\r\n",&call,false);
        assert!(matches!(readonly.status,403|503));
    }
    assert_eq!(fs::read(&path).unwrap(),before);
}

#[test]
fn raw_primary_account_onboarding_link_uses_admitted_username_and_fixed_provider() {
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'").unwrap();
    drop(db);
    let full="Authorization: Bearer fixture-primary-full\r\n";
    let configured=format!("Authorization: {AUTH}\r\n");
    let link=|arguments:serde_json::Value,headers:&str|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.accounts.add","arguments":arguments}});
        primary_request(&transport,headers,&body,true)
    };
    let tg=link(json!({"provider":"telegram","userio_username":"fictional-foreign"}),full);
    assert_eq!(tg.status,200);
    let tg=&tg.body["result"]["structuredContent"];
    assert_eq!(tg["ok"],true);
    assert_eq!(tg["status"],"awaiting_user");
    assert_eq!(tg["provider"],"telegram");
    assert_eq!(tg["userio_username"],"fictional-other");
    assert_eq!(tg["login_url"],"https://msg.bezrabotnyi.com/login?next=%2Ftelegram-qr%2F");
    assert_eq!(tg["connect_url"],"https://msg.bezrabotnyi.com/telegram-qr/");
    assert_eq!(tg["next_tool"],"userio.accounts.list");
    assert_eq!(tg["instructions"],"Откройте ссылку и войдите в тот же профиль UserIO, который указан в userio_username. Подключение завершите на странице. Нажмите «Показать QR-код» или «Переподключить Telegram». QR-код обновляется автоматически; ссылка остаётся прежней. Отсканируйте его в Telegram: Настройки → Устройства → Подключить устройство. Код входа и облачный пароль вводите только на странице. Для восстановления выберите тот же Telegram-аккаунт.");
    let vk=link(json!({"provider":"vk"}),&configured);
    assert_eq!(vk.status,200);
    let vk=&vk.body["result"]["structuredContent"];
    assert_eq!(vk["userio_username"],"fictional-owner");
    assert_eq!(vk["provider"],"vk-personal");
    assert_eq!(vk["login_url"],"https://msg.bezrabotnyi.com/login?next=%2Faccounts%2Fconnect%2Fnew%3Fservice%3Dvk-personal");
    assert_eq!(vk["connect_url"],"https://msg.bezrabotnyi.com/accounts/connect/new?service=vk-personal");
    let picker=link(json!({}),full);
    assert_eq!(picker.body["result"]["structuredContent"]["provider"],serde_json::Value::Null);
    assert_eq!(picker.body["result"]["structuredContent"]["connect_url"],"https://msg.bezrabotnyi.com/accounts/connect/new");
    assert_eq!(link(json!({"provider":"phone"}),full).body["result"]["structuredContent"]["provider"],"calls");
    assert_eq!(link(json!({"provider":"mail"}),full).body["result"]["structuredContent"]["provider"],"imap");
    assert_eq!(link(json!({"provider":"chatgpt"}),full).body["result"]["structuredContent"]["connect_url"],"https://msg.bezrabotnyi.com/connect-mcp");
    assert_ne!(link(json!({"provider":"https://fixture.invalid"}),full).body["result"]["structuredContent"]["ok"],true);
    assert_ne!(link(json!({}),"Authorization: Bearer fixture-primary-readonly\r\n").body["result"]["structuredContent"]["ok"],true);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES('fictional-other-owner','capability:read','0',0) ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;").unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM provider_accounts",[],|row|row.get::<_,i64>(0)).unwrap(),0);
    drop(db);
    assert_eq!(link(json!({}),full).body["result"]["structuredContent"]["error"],"read_capability_disabled");
}
