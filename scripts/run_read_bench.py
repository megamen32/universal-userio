from pathlib import Path
import json, sqlite3, time, urllib.request
from http.server import ThreadingHTTPServer
from threading import Thread
from universal_userio.runtime import build_service
from universal_userio.http_api import handler
from universal_userio.mcp_annotations import PROVEN_READ_TOOLS
from universal_userio.mcp_catalog import TOOL_SPECS

ROOT=Path(__file__).resolve().parent.parent
DB=ROOT/"bench.sqlite3"
ENV={"USERIO_DB_PATH":str(DB),"USERIO_AI_ENDPOINT":"http://127.0.0.1:4000/v1","USERIO_AI_TOKEN":"synthetic","USERIO_AI_MODEL":"synthetic"}
service=build_service(ENV)
server=ThreadingHTTPServer(("127.0.0.1",0),handler(service,token="bench-token"))
thread=Thread(target=server.serve_forever,daemon=True); thread.start()
base=f"http://127.0.0.1:{server.server_port}/mcp"
row=service._store._connection.execute("SELECT id FROM conversations ORDER BY updated_at ASC LIMIT 1").fetchone()
old_chat=str(row[0]) if row else ""
row=service._store._connection.execute("SELECT id FROM conversations ORDER BY updated_at DESC LIMIT 1").fetchone()
new_chat=str(row[0]) if row else ""
specs={s.name:s for s in TOOL_SPECS if s.name in PROVEN_READ_TOOLS}
def args(name, old=False):
    chat=old_chat if old else new_chat
    return {
      "search":{"query":"common"},
      "fetch":{"id":chat},
      "userio.channels.list":{"channel":"sms","limit":100,"search":"common","scope":"conversation","match_type":"exact","offset":0},
      "userio.channels.search":{"query":"common","scope":"conversation","match_type":"exact","limit":100,"offset":1000},
      "userio.channels.read":{"channel":"sms","chat_id":chat,"history_limit":100,"before_id":200000},
      "userio.workspace.poll":{"after":0,"limit":100},
      "userio.workspace.claim_log":{"event_seq":1},
      "userio.workspace.policy.chats.list":{"source":"sms","limit":200,"offset":1000},
      "userio.workspace.policy.evaluate":{"conversation_id":chat},
      "userio.inbox.list_new":{"limit":100,"channel":"sms"},
      "userio.conversation.get":{"conversation_id":chat},
      "userio.accounts.list":{},
      "userio.messenger.events":{"account_ref":"sms","after":0,"limit":100},
      "userio.messenger.capabilities":{"account_ref":"sms"},
      "userio.messenger.get":{"action_id":"missing"},
      "userio.calls.matrix.get":{"call_id":"missing"},
      "userio.calls.telegram.get":{"call_id":"missing"},
      "userio.calls.dion.get":{"call_id":"missing"},
      "userio.meetings.telemost.get":{"meeting_id":"missing"},
      "userio.diagnostic.get":{"conversation_id":chat},
      "userio.messenger.question.audit":{"event_seq":1},
      "userio.workspace.exclusions.list":{},
      "userio.workspace.policy.get":{},
      "userio.workspace.triage.get":{},
      "userio.messenger.events": {"account_ref":"sms","after":200000,"limit":100},
      "userio.messenger.capabilities":{"account_ref":"sms"},
    }.get(name,{})
def call(name, payload):
    body=json.dumps({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":payload}}).encode()
    req=urllib.request.Request(base,data=body,method="POST",headers={"Authorization":"Bearer bench-token","Content-Type":"application/json","Accept":"application/json, text/event-stream","MCP-Protocol-Version":"2026-07-28","Mcp-Method":"tools/call","Mcp-Name":name,"Origin":base.rsplit("/mcp",1)[0]})
    try:
        with urllib.request.urlopen(req,timeout=30) as r: r.read()
    except Exception: pass
out=[]
for name in sorted(specs):
    times=[]
    for i in range(3):
        t=time.perf_counter(); call(name,args(name,old=bool(i==2))); times.append(time.perf_counter()-t)
    out.append({"name":name,"median":round(sorted(times)[1],4),"runs":[round(x,4) for x in times]})
print(json.dumps(out,ensure_ascii=False))
server.shutdown(); server.server_close(); service._store.close()
