"""Existing named Gmail outbox MIME and stdlib SMTP wire over fictional socket."""
import base64,email,email.policy,json,smtplib
from pathlib import Path
from types import SimpleNamespace
from universal_userio.adapters import HimalayaGmailOutbox

FIXTURE=Path(__file__).resolve().parents[1]/"rust/userio-read-store/tests/fixtures/gmail_smtp_legacy_wire.json"
ALIAS="fixture-gmail"
SENDER="fixture@gmail.invalid"
PEER="recipient@example.invalid"
DRAFT="action_"+"a"*64
SOURCE="source@example.invalid"
SUBJECT="Re: Тема fixture"
BODY="Первая строка\n.literal dot\nlast"
FIXTURE_PHRASE="fixture-password"
GREETING=b"220 fictional ESMTP ready\r\n"
def named_mime():
    raw=[]
    def runner(argv,**kw):
        assert argv[-2:]==["message","send"]
        assert "--account" in argv and argv[argv.index("--account")+1]==ALIAS
        raw.append(kw["input"])
        return SimpleNamespace(returncode=0,stderr="")
    outbox=HimalayaGmailOutbox(binary="fixture",config="fixture",runner=runner)
    outbox._save_sent_copy=lambda **_: "not_saved_rejected"
    receipt=outbox.send_message(account=ALIAS,sender=SENDER,recipient=PEER,message_id=SOURCE,body=BODY,draft_id=DRAFT,subject=SUBJECT)
    parsed=email.message_from_string(raw[0],policy=email.policy.default)
    assert receipt.endswith(":not_saved_rejected")
    return raw[0],{"from":str(parsed["From"]),"to":str(parsed["To"]),"subject":str(parsed["Subject"]),"message_id":str(parsed["Message-ID"]),"in_reply_to":str(parsed["In-Reply-To"]),"references":str(parsed["References"]),"body":parsed.get_content().replace("\r\n","\n").replace("\r","\n")}
class Socket:
    def __init__(self,mode):
        self.mode=mode;self.tls=False;self.buffer=bytearray(GREETING);self.turns=[];self.in_data=False
    def makefile(self,*_):return self
    def readline(self,limit=-1):
        if not self.buffer:return b""
        end=self.buffer.index(b"\n")+1
        if limit>=0:end=min(end,limit)
        val=bytes(self.buffer[:end]);del self.buffer[:end];return val
    def close(self):pass
    def shutdown(self,*_):pass
    def sendall(self,data):
        if self.in_data:
            assert data.endswith(b"\r\n.\r\n")
            self.in_data=False;self.raw=data
            response={"accepted":b"250 queued fixture\r\n","rejected":b"550 rejected fixture\r\n","lost":b""}[self.mode]
            self.turns.append({"command":"<DATA>","response":response.decode()})
            self.buffer.extend(response);return
        command=data.rstrip(b"\r\n").decode()
        word,*suffix=command.split(" ",1);command=word.upper()+(" "+suffix[0] if suffix else "")
        if word.upper()=="EHLO":
            response=b"250-fictional\r\n250 AUTH PLAIN\r\n" if self.tls else b"250-fictional\r\n250 STARTTLS\r\n"
        elif command=="STARTTLS":assert not self.tls;response=b"220 ready TLS\r\n"
        elif command.startswith("AUTH PLAIN "):
            assert self.tls and base64.b64decode(command.split()[-1])==b"\x00fixture@gmail.invalid\x00fixture-password"
            response=b"235 authenticated\r\n"
        elif command==f"MAIL FROM:<{SENDER}>":assert self.tls;response=b"250 sender\r\n"
        elif command==f"RCPT TO:<{PEER}>":response=b"250 recipient\r\n"
        elif command=="DATA":self.in_data=True;response=b"354 continue\r\n"
        elif command=="QUIT":response=b"221 bye\r\n"
        elif command=="RSET":response=b"250 reset\r\n"
        else:raise AssertionError(command)
        self.turns.append({"command":command,"response":response.decode()});self.buffer.extend(response)
class Context:
    def wrap_socket(self,sock,**kwargs):
        assert kwargs["server_hostname"]=="smtp.gmail.com";sock.tls=True;return sock
class Smtp(smtplib.SMTP):
    def __init__(self,mode):
        self.mock=Socket(mode);super().__init__("smtp.gmail.com",587,local_hostname="userio.local",timeout=30)
    def _get_socket(self,host,port,timeout):
        assert (host,port,timeout)==("smtp.gmail.com",587,30);return self.mock

def reference():
    raw,header=named_mime()
    cases={}
    for mode in ("accepted","rejected","lost"):
        server=Smtp(mode)
        server.ehlo("userio.local");server.starttls(context=Context());server.ehlo("userio.local");server.login(SENDER,FIXTURE_PHRASE)
        try:
            server.sendmail(SENDER,[PEER],raw)
            status="accepted"
        except smtplib.SMTPDataError:status="rejected"
        except smtplib.SMTPServerDisconnected:status="unknown"
        if status=="accepted":server.quit()
        assert status=={"accepted":"accepted","rejected":"rejected","lost":"unknown"}[mode]
        cases[mode]={"greeting":GREETING.decode(),"turns":server.mock.turns,"status":status}
    return {"draft":{"alias":ALIAS,"sender":SENDER,"peer":PEER,"source_message_id":SOURCE,"action_id":DRAFT,"subject":SUBJECT,"body":BODY,"password":FIXTURE_PHRASE},"headers":header,"cases":cases}

def test_legacy_named_gmail_and_stdlib_smtp_fixture():
    assert reference()==json.loads(FIXTURE.read_text())
