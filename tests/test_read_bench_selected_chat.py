from pathlib import Path
import sys
sys.path.insert(0,str(Path(__file__).resolve().parents[1] / "scripts"))
import sqlite3
from types import SimpleNamespace
from universal_userio.mcp_company_search import _decode
from run_read_bench import _arguments_for_chat

def test_selected_chat_arguments():
    db=sqlite3.connect(':memory:')
    db.executescript('''
    CREATE TABLE provider_accounts(user_id,id);
    INSERT INTO provider_accounts VALUES('owner','sms');
    CREATE TABLE conversations(user_id,id,source,account_ref);
    INSERT INTO conversations VALUES('owner','old','sms','sms'),('owner','new','gmail:synthetic','g-ref'),('other','new','telegram','other-ref');
    CREATE TABLE messages(user_id,source,message_id,conversation_id,received_at);
    INSERT INTO messages VALUES('owner','sms','old-message','old',1),('other','telegram','other-message','new',99),('owner','gmail:synthetic','new-message','new',2);
    CREATE TABLE message_attachments(user_id,source,message_id);
    INSERT INTO message_attachments VALUES('owner','sms','old-message'),('owner','gmail:synthetic','new-message'),('other','telegram','other-message');
    CREATE TABLE workspace_events(user_id,conversation_id,seq);
    INSERT INTO workspace_events VALUES('owner','old',1),('owner','new',2),('other','new',3);
    ''')
    store=SimpleNamespace(_connection=db,_user=lambda _: 'owner')
    payload=_arguments_for_chat(store,'new')
    assert _decode(payload['fetch']['id'])==['gmail:synthetic','g-ref','new','new-message']
    assert payload['userio.messenger.attachments.get']=={'source':'gmail:synthetic','message_id':'new-message'}
    assert payload['userio.workspace.claim_log']['event_seq']==2
    assert payload['userio.channels.read']=={'chat_id':'new','include_images':False}
    db.close()
