import json
import os
import signal
import subprocess
import sys
import textwrap
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from universal_userio.contracts import InboxMessage
from universal_userio.gmail_ingress import GmailMessage, UserIOIngressClient, poll_once as gmail_poll
from universal_userio.sms_ingress import poll_once as sms_poll
from universal_userio.max_ingress import message_envelope
import pytest
class CoreStore:
 def __init__(self): self.messages={}; self.cursors={}; self.available=True
 def serve(self):
  store=self
  class H(BaseHTTPRequestHandler):
   def log_message(self,*a): pass
   def do_GET(self):
    if not store.available: self.send_error(503); return
    if self.path=='/v1/accounts': return self.reply({'accounts':[{'id':'sms','provider':'sms','enabled':True,'transport':'native','capabilities':['read']}]})
    source=self.path.rsplit('/',1)[-1]; return self.reply({'cursor':store.cursors.get(source),'recent_message_ids':list(store.messages)})
   def do_POST(self):
    if not store.available: self.send_error(503); return
    n=int(self.headers.get('Content-Length','0')); p=json.loads(self.rfile.read(n))
    if self.path=='/v1/messages': store.messages.setdefault(p['message']['message_id'],p['message'])
    else: store.cursors[self.path.rsplit('/',1)[-1]]=p['cursor']
    return self.reply({})
   def reply(self,p):
    b=json.dumps(p).encode(); self.send_response(200); self.send_header('Content-Length',str(len(b))); self.end_headers(); self.wfile.write(b)
  self.server=HTTPServer(('127.0.0.1',0),H); threading.Thread(target=self.server.serve_forever,daemon=True).start(); return f'http://127.0.0.1:{self.server.server_port}'
 def close(self): self.server.shutdown()
class G:
 def __init__(self,m): self.m=m
 def history(self,**k): return {'messages':[self.m],'next_after_id':1,'snapshot_id':0,'has_more':False,'pending_ids':[]}
class R:
 def poll(self,*a,**k): return [GmailMessage('same-id','1','sender@example.test','same text')],'same-id'
def test_real_pollers_restart_deduplicate_and_keep_cursor_after_store():
 s=CoreStore(); u=s.serve()
 try:
  x=UserIOIngressClient(u,'token'); x.accounts=lambda:[{'id':'sms','provider':'sms','enabled':True,'transport':'native','capabilities':['read']}]
  assert sms_poll(x,G(InboxMessage('sms','same-id','peer','same text',1000.0)))==1; assert s.cursors
  g=UserIOIngressClient(u,'token'); g.accounts=lambda:[{'id':'gmail-test','provider':'gmail','source':'gmail:test'}]
  g._mail_account_bindings={'gmail:test':'gmail-test'}
  assert gmail_poll(g,{'test':R()},limit=10)==1; assert len(s.messages)==1
 finally: s.close()
def test_core_unavailable_during_arrival_leaves_cursor_unadvanced():
 s=CoreStore(); u=s.serve()
 try:
  x=UserIOIngressClient(u,'token'); x.accounts=lambda:[{'id':'sms','provider':'sms','enabled':True,'transport':'native','capabilities':['read']}]; s.available=False
  try: sms_poll(x,G(InboxMessage('sms','x','p','body',1000.0)))
  except Exception: pass
  assert s.cursors=={}
 finally: s.close()
def test_max_message_identity_is_stable_for_same_second():
 r={'id':'42','time':1000,'sender':'peer','text':'same text'}; a=message_envelope(r,chat_id='chat',own_id='me'); b=message_envelope(dict(r),chat_id='chat',own_id='me')
 assert a['message_id']==b['message_id']=='max-chat-42'; assert a['received_at']==b['received_at']==1.0


@pytest.mark.parametrize(("signum", "returncode"), (("SIGTERM", 0), ("SIGKILL", -signal.SIGKILL)))
def test_restart_after_signal_between_delivery_and_cursor_write(signum, returncode):
    s = CoreStore(); u = s.serve()
    try:
        child_script = textwrap.dedent(
            """
            import os, signal, threading
            from universal_userio.contracts import InboxMessage
            from universal_userio.gmail_ingress import UserIOIngressClient
            from universal_userio.sms_ingress import poll_once
            from universal_userio.graceful_stop import Stopped, install_stop_signals

            class Gateway:
                def history(self, **kwargs):
                    return {
                        "messages": [InboxMessage("sms", "same-id", "peer", "same text", 1000.0)],
                        "next_after_id": 1, "snapshot_id": 0,
                        "has_more": False, "pending_ids": [],
                    }

            class KillingSink(UserIOIngressClient):
                def accounts(self):
                    return [{
                        "id": "sms", "provider": "sms", "enabled": True,
                        "transport": "native", "capabilities": ["read"],
                    }]

                def send_message(self, **kwargs):
                    super().send_message(**kwargs)
                    os.kill(os.getpid(), getattr(signal, os.environ["TEST_SIGNAL"]))

            sink = KillingSink(os.environ["CORE_URL"], "token")
            stop = threading.Event()
            interruptible = install_stop_signals(stop)
            try:
                with interruptible():
                    poll_once(sink, Gateway())
            except Stopped:
                raise SystemExit(0)
            """
        )
        env = os.environ.copy()
        env.update(CORE_URL=u, TEST_SIGNAL=signum, PYTHONPATH="src")
        child = subprocess.run(
            [sys.executable, "-c", child_script],
            cwd=".",
            env=env,
            timeout=10,
        )
        assert child.returncode == returncode
        retry = UserIOIngressClient(u, "token")
        retry.accounts = lambda: [{
            "id": "sms", "provider": "sms", "enabled": True,
            "transport": "native", "capabilities": ["read"],
        }]
        assert sms_poll(retry, G(InboxMessage("sms", "same-id", "peer", "same text", 1000.0))) == 1
        assert len(s.messages) == 1
        assert s.cursors
    finally:
        s.close()


@pytest.mark.parametrize(("signum", "returncode"), (("SIGTERM", 0), ("SIGKILL", -signal.SIGKILL)))
def test_gmail_restart_after_signal_between_delivery_and_cursor_write(signum, returncode):
    s = CoreStore(); u = s.serve()
    try:
        child_script = textwrap.dedent(
            """
            import os, signal, threading
            from universal_userio.gmail_ingress import GmailMessage, UserIOIngressClient, poll_once
            from universal_userio.graceful_stop import Stopped, install_stop_signals

            class Reader:
                def poll(self, cursor, *, limit, known_message_ids):
                    return [GmailMessage("same-id", "1", "sender@example.test", "same text")], "next"

            class KillingSink(UserIOIngressClient):
                def send(self, account, message):
                    super().send(account, message)
                    os.kill(os.getpid(), getattr(signal, os.environ["TEST_SIGNAL"]))

            sink = KillingSink(os.environ["CORE_URL"], "token")
            sink._mail_account_bindings = {"gmail:test": "gmail-test"}
            stop = threading.Event()
            interruptible = install_stop_signals(stop)
            try:
                with interruptible():
                    poll_once(sink, {"test": Reader()}, limit=10)
            except Stopped:
                raise SystemExit(0)
            """
        )
        env = os.environ.copy()
        env.update(CORE_URL=u, TEST_SIGNAL=signum, PYTHONPATH="src")
        child = subprocess.run(
            [sys.executable, "-c", child_script],
            cwd=".",
            env=env,
            timeout=10,
        )
        assert child.returncode == returncode
        retry = UserIOIngressClient(u, "token")
        retry._mail_account_bindings = {"gmail:test": "gmail-test"}
        assert gmail_poll(retry, {"test": R()}, limit=10) == 1
        assert len(s.messages) == 1
        assert s.cursors
    finally:
        s.close()
