"""Actual operator-selected restore/staged migration, fictional closed backup only."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import shutil
import sys
import tempfile


def check(binary: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="userio-staged-writer-") as raw:
        root = Path(raw).resolve()
        source, stage, evidence, wrong_stage = [root / n for n in ("source", "stage", "evidence", "wrong")]
        for directory in (source, stage, evidence, wrong_stage):
            directory.mkdir(mode=0o700)
        backup = source / "closed-backup.sqlite3"
        with sqlite3.connect(backup) as db:
            db.executescript("CREATE TABLE fixture(value TEXT); INSERT INTO fixture VALUES('fictional'); PRAGMA user_version=17;")
        db.close()
        backup.chmod(0o600)
        digest = hashlib.sha256(backup.read_bytes()).hexdigest()

        def run(selected_digest, destination=stage):
            return subprocess.run(
                [str(binary), "--rehearse-staged-writer", str(backup), selected_digest,
                 str(destination), str(evidence)],
                capture_output=True, text=True, timeout=30, check=False,
                env={**os.environ, "USERIO_DB_PATH": str(root / "must-not-open.sqlite3")},
            )

        invalid = run("0" * 64, wrong_stage)
        assert invalid.returncode != 0 and not list(wrong_stage.iterdir())
        good = run(digest)
        assert good.returncode == 0, (good.returncode, good.stderr, good.stdout)
        receipt = json.loads(good.stdout)
        assert receipt["status"] == "incomplete" and receipt["writer_activated"] is False
        assert receipt["schema_marker"] == 17 and "WritableCustody" in receipt["missing"]
        candidate = stage / "native-writer-restore.sqlite3"
        assert candidate.is_file()
        with sqlite3.connect(f"{candidate.as_uri()}?mode=ro", uri=True) as db:
            assert db.execute("SELECT value FROM fixture").fetchall() == [("fictional",)]
            assert db.execute("SELECT count(*) FROM sqlite_schema WHERE name IN ('users','conversations')").fetchone() == (0,)
            assert db.execute("PRAGMA user_version").fetchone() == (17,)
        db.close()
        assert (evidence / "backup-1.sqlite3").is_file() and (evidence / "receipt-1.json").is_file()
        before = candidate.read_bytes()
        duplicate = run(digest)
        assert duplicate.returncode != 0 and candidate.read_bytes() == before
        assert hashlib.sha256(backup.read_bytes()).hexdigest() == digest
        assert not (root / "must-not-open.sqlite3").exists()

        # Same actual native process through the existing release operator
        # entrypoint, with protected historical baseline and pinned digest.
        receipt_dir, stage2, evidence2 = [root / n for n in ("baseline", "stage2", "evidence2")]
        for directory in (receipt_dir, stage2, evidence2):
            directory.mkdir(mode=0o700)
        backend, voice, revision = "a"*64, "b"*64, "c"*40
        def container(role, identity):
            return {"Name":"/"+role,"Id":identity,"Image":"sha256:"+"d"*64,
                    "State":{"Running":True},
                    "Mounts":[{"Type":"bind","Source":"/fictional/live-volume",
                               "Destination":"/var/lib/universal-userio","RW":True}]}
        # Cargo's debug executable may be hard-linked to its dep artifact.
        # The installed candidate contract requires a private single-link ELF.
        candidate_binary = root / "candidate-elf"
        shutil.copyfile(binary, candidate_binary)
        candidate_binary.chmod(0o755)
        manifest = root / "candidate-manifest.txt"
        binary_digest = hashlib.sha256(binary.read_bytes()).hexdigest()
        assert hashlib.sha256(candidate_binary.read_bytes()).hexdigest() == binary_digest
        manifest.write_text("sqlite_binding=libsqlite3-sys@0.35.0\nsqlite_linkage=static\nsqlite_runtime_metadata=compatible\nnative_server_sha256=" + binary_digest + "\n")
        manifest.chmod(0o600)
        baseline = receipt_dir / "baseline.json"
        baseline.write_text(json.dumps({"backend":container("userio-backend",backend),
            "others":{"userio-voice":container("userio-voice",voice)}}))
        baseline.chmod(0o600)
        wrapper = Path(__file__).resolve().with_name("container_release.py")
        wrapped = subprocess.run([sys.executable, str(wrapper), "native-writer-rehearsal",
            "--revision", revision, "--expected-container", backend, "--receipt-directory", str(receipt_dir),
            "--native-binary", str(candidate_binary), "--native-binary-manifest", str(manifest),
            "--native-binary-sha256", binary_digest, "--closed-backup", str(backup),
            "--closed-backup-sha256", digest, "--stage-directory", str(stage2), "--stage-evidence-directory", str(evidence2)],
            capture_output=True, text=True, timeout=70, check=False)
        assert wrapped.returncode == 0, (wrapped.stderr, wrapped.stdout)
        observed = json.loads(wrapped.stdout)
        assert observed["runtime_activation"] == "unavailable" and observed["revision"] == revision
        assert observed["schema_marker"] == 17 and "WritableCustody" in observed["missing"]
        durable = evidence2 / "rehearsal-receipt.json"
        assert durable.is_file() and durable.stat().st_mode & 0o777 == 0o600
        assert json.loads(durable.read_text())["binary_sha256"] == binary_digest

def check_activated_primary(binary: Path) -> None:
    import http.client
    import selectors
    import time
    with tempfile.TemporaryDirectory(prefix="userio-activated-stage-") as raw:
        root = Path(raw).resolve()
        source, stage, evidence = [root / n for n in ("source", "stage", "evidence")]
        for directory in (source, stage, evidence):
            directory.mkdir(mode=0o700)
        backup = source / "closed-backup.sqlite3"
        with sqlite3.connect(backup) as db:
            db.executescript("""
            CREATE TABLE users(id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL COLLATE NOCASE,
                password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
                role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL,auth_kind TEXT NOT NULL DEFAULT 'password');
            CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
            CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,
                created_at REAL NOT NULL,revoked_at REAL,kind TEXT NOT NULL DEFAULT 'personal',
                token_type TEXT NOT NULL DEFAULT 'access',expires_at REAL,oauth_client_id TEXT,scope TEXT);
            CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL,
                PRIMARY KEY(user_id,key));
            CREATE TABLE provider_accounts(user_id TEXT NOT NULL,id TEXT NOT NULL,provider TEXT NOT NULL,
                display_name TEXT NOT NULL,can_read INTEGER NOT NULL,can_reply INTEGER NOT NULL,credential_ref TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,PRIMARY KEY(user_id,id));
            INSERT INTO users VALUES('fictional-owner','fixture',X'01',X'02',1,'owner',1,1,'password');
            INSERT INTO users VALUES('foreign-user','foreign-fixture',X'01',X'02',1,'user',2,2,'password');
            INSERT INTO provider_accounts VALUES('foreign-user','email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa','email','foreign-fixture',1,0,'connector:aaaaaaaaaaaaaaaaaaaaaaaa',1);
            INSERT INTO provider_accounts VALUES('fictional-owner','sms:fixture','sms','Fictional SMS',1,1,'sms-agent:fixture',1);
            CREATE TABLE conversations(user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_key TEXT NOT NULL,
                route_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,
                identity_id TEXT,response_mode TEXT NOT NULL DEFAULT 'approve',updated_at REAL NOT NULL,
                account_ref TEXT NOT NULL DEFAULT '', PRIMARY KEY(user_id,id),UNIQUE(user_id,conversation_key));
            INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref)
              VALUES('fictional-owner','fixture-chat','sms:sms:fixture:fixture-peer','route','sms','fixture-peer',1,'sms:fixture'),
              ('foreign-user','foreign-chat','email:foreign','route','email','foreign-peer',1,'email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa');

            INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
            INSERT INTO user_preferences VALUES('fictional-owner','capability:read','1',1);
            """)
            salt=b"fictional-salt!!"
            proof=hashlib.pbkdf2_hmac("sha256",b"fictional-phrase",salt,310000)
            db.execute("UPDATE users SET password_salt=?,password_hash=?,password_iterations=310000 WHERE id='fictional-owner'",(salt,proof))
            for identifier, token, scope in (("fixture-full","fictional-personal","full_access"), ("fixture-read","fictional-readonly","read_only")):
                db.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,expires_at,scope) VALUES(?,'fictional-owner',?,1,4102444800,?)",
                           (identifier, hashlib.sha256(token.encode()).digest(), scope))
        db.close()
        backup.chmod(0o600)
        digest = hashlib.sha256(backup.read_bytes()).hexdigest()
        # The real release operator must consume a prior exact owner-complete
        # rehearsal, not synthesize a writable receipt from a raw path.
        prior_stage, prior_evidence, receipt_dir = [root/n for n in ("prior-stage","prior-evidence","baseline")]
        for directory in (prior_stage,prior_evidence,receipt_dir): directory.mkdir(mode=0o700)
        backend,voice,revision="a"*64,"b"*64,"c"*40
        def container(role, identity):
            return {"Name":"/"+role,"Id":identity,"Image":"sha256:"+"d"*64,"State":{"Running":True},
                    "Mounts":[{"Type":"bind","Source":"/fictional/live-volume","Destination":"/var/lib/universal-userio","RW":True}]}
        baseline=receipt_dir/"baseline.json"
        baseline.write_text(json.dumps({"backend":container("userio-backend",backend),
            "others":{"userio-voice":container("userio-voice",voice)}}))
        baseline.chmod(0o600)
        candidate_binary=root/"candidate-elf"
        shutil.copyfile(binary,candidate_binary);candidate_binary.chmod(0o755)
        binary_digest=hashlib.sha256(candidate_binary.read_bytes()).hexdigest()
        manifest=root/"candidate-manifest.txt"
        manifest.write_text("sqlite_binding=libsqlite3-sys@0.35.0\nsqlite_linkage=static\nsqlite_runtime_metadata=compatible\nnative_server_sha256="+binary_digest+"\n")
        manifest.chmod(0o600)
        wrapper=Path(__file__).resolve().with_name("container_release.py")
        common=["--revision",revision,"--expected-container",backend,"--receipt-directory",str(receipt_dir),
            "--native-binary",str(candidate_binary),"--native-binary-manifest",str(manifest),"--native-binary-sha256",binary_digest,
            "--closed-backup",str(backup),"--closed-backup-sha256",digest]
        rehearsal=subprocess.run([sys.executable,str(wrapper),"native-writer-rehearsal",*common,
            "--stage-directory",str(prior_stage),"--stage-evidence-directory",str(prior_evidence)],
            capture_output=True,text=True,timeout=70)
        assert rehearsal.returncode==0,(rehearsal.stdout,rehearsal.stderr)
        assert json.loads(rehearsal.stdout)["missing"]==["WritableCustody"]
        # Direct activation without actual intent must not touch the new stage.
        denied=subprocess.run([str(binary),"--serve-staged-writer",str(backup),digest,str(stage),str(evidence),"0"*64,"--port","0"],
            capture_output=True,timeout=10,env={**os.environ,"USERIO_API_TOKEN":"fictional-stage-service","USERIO_INBOUND_CONNECTORS":"[]"})
        assert denied.returncode!=0 and not list(stage.iterdir()) and not list(evidence.iterdir())
        process = subprocess.Popen([sys.executable,str(wrapper),"native-writer-activate-stage",*common,
            "--stage-directory",str(stage),"--stage-evidence-directory",str(evidence),"--rehearsal-evidence-directory",str(prior_evidence),
            "--port","0"],stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            env={**os.environ,"USERIO_API_TOKEN":"fictional-stage-service","USERIO_INBOUND_CONNECTORS":"[]",
                 "USERIO_DB_PATH":str(root/"must-not-open.sqlite3")})
        try:
            with selectors.DefaultSelector() as selector:
                selector.register(process.stdout, selectors.EVENT_READ)
                assert selector.select(30), "no staged listener"
                line = process.stdout.readline().decode().strip()
            assert line.startswith("USERIO_NATIVE_LISTEN=127.0.0.1:"), (line, process.poll())
            port = int(line.rsplit(":",1)[1])
            intent=evidence/"activation-intent.json"
            activated=evidence/"activated-stage-receipt.json"
            assert intent.is_file() and activated.is_file() and activated.stat().st_mode & 0o777==0o600
            receipt=json.loads(activated.read_text())
            assert receipt["status"]=="staged_writer_activated" and receipt["production_ready"] is False
            assert receipt["schema_marker"]==1 and receipt["binary_sha256"]==binary_digest
            assert receipt["activation_intent_sha256"]==hashlib.sha256(intent.read_bytes()).hexdigest()
            assert receipt["rehearsal_sha256"]==hashlib.sha256((prior_evidence/"rehearsal-receipt.json").read_bytes()).hexdigest()
            def request(auth, name, args, expected):
                c = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
                try:
                    c.request("POST","/mcp",json.dumps({"jsonrpc":"2.0","id":9,"method":"tools/call",
                        "params":{"name":name,"arguments":args}}),
                        {"Authorization":"Bearer "+auth,"Accept":"application/json","Content-Type":"application/json","Sec-Fetch-Site":"same-origin"})
                    reply=c.getresponse()
                    body=json.loads(reply.read())
                    assert reply.status == expected, (reply.status,body)
                    return body
                finally: c.close()
            def triage(auth, args):
                return request(auth,"userio.workspace.triage.set",args,200)["result"]["structuredContent"]
            def read(auth):
                return request(auth,"userio.workspace.triage.get",{},200)["result"]["structuredContent"]
            assert triage("fictional-stage-service",{"enabled":False})["ok"] is True
            assert read("fictional-stage-service")["settings"]["enabled"] is False
            assert triage("fictional-personal",{"threshold":0.55})["ok"] is True
            assert read("fictional-personal")["settings"]["threshold"] == 0.55
            request("fictional-readonly","userio.workspace.triage.set",{"enabled":True},503)
            request("fictional-wrong","userio.workspace.triage.set",{"enabled":True},503)
            def login(phrase,expected,extra=None):
                connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
                try:
                    headers={"Content-Type":"application/json","Sec-Fetch-Site":"same-origin"}
                    headers.update(extra or {})
                    connection.request("POST","/auth/login",json.dumps({"username":" FIXTURE ","password":phrase}),headers)
                    response=connection.getresponse(); result=json.loads(response.read())
                    assert response.status==expected and response.getheader("Cache-Control")=="no-store"
                    return result
                finally: connection.close()
            assert login("fictional-wrong",401)=={"error":"invalid credentials"}
            login("fictional-phrase",403,{"Origin":"https://fictional.invalid"})
            issued=login("fictional-phrase",200)
            assert issued["user"]=={"id":"fictional-owner","username":"fixture","role":"owner"}
            assert issued["token_type"]=="Bearer" and issued["token"].startswith("uio_") and len(issued["token"])==47
            assert read(issued["token"])["settings"]["threshold"]==0.55
            def principal(auth,expected):
                connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
                try:
                    connection.request("GET","/v1/connection-principal",headers={"Authorization":"Bearer "+auth})
                    response=connection.getresponse(); result=json.loads(response.read())
                    assert response.status==expected and response.getheader("Cache-Control")=="no-store"
                    return result
                finally: connection.close()
            assert principal(issued["token"],200)=={"user_id":"fictional-owner","username":"fixture","can_manage":True}
            assert principal("fictional-stage-service",200)=={"user_id":"fictional-owner","username":"fixture","can_manage":False}
            assert principal("fictional-readonly",403)=={"error":"read_only_token"}
            principal("fictional-wrong",503)

            from urllib.parse import urlencode
            def web_login(phrase,next_path,expected,origin=None):
                connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
                try:
                    headers={"Content-Type":"application/x-www-form-urlencoded","Sec-Fetch-Site":"same-origin"}
                    if origin is not None: headers["Origin"]=origin
                    connection.request("POST","/auth/session",urlencode({"username":"fixture","password":phrase,"next":next_path}),headers)
                    response=connection.getresponse(); body=response.read()
                    assert response.status==expected and response.getheader("Cache-Control")=="no-store"
                    return response.getheader("Set-Cookie"),response.getheader("Location"),body
                finally: connection.close()
            cookie,location,body=web_login("wrong-fictional-phrase","/dashboard",401)
            assert cookie is None and location is None and "Неверный логин или пароль.".encode() in body
            assert web_login("fictional-phrase","/dashboard",403,"https://fictional.invalid")[0] is None
            cookie,location,body=web_login("fictional-phrase","//fictional.invalid",302,f"http://127.0.0.1:{port}")
            assert location=="/" and body==b""
            value,attributes=cookie.split(";",1)
            assert attributes==" Max-Age=43200; Path=/; HttpOnly; SameSite=Lax"
            session=value.removeprefix("userio_web_session=")
            assert len(session)==43
            connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
            connection.request("GET","/v1/connection-principal",headers={"Cookie":value})
            reply=connection.getresponse()
            assert reply.status==200 and json.loads(reply.read())=={"user_id":"fictional-owner","username":"fixture","can_manage":True}
            connection.close()
            def web_lifecycle(method,path,headers=None):
                connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
                try:
                    connection.request(method,path,headers=headers or {})
                    response=connection.getresponse(); body=response.read()
                    assert response.getheader("Cache-Control")=="no-store"
                    return response.status,response.getheader("Location"),response.getheader("Set-Cookie"),body
                finally: connection.close()
            login_path="/login?next=%2Fapp%3Fx%3D1%26y%3D2"
            status,location,set_cookie,page=web_lifecycle("GET",login_path)
            assert status==200 and location is None and set_cookie is None
            assert b'action="/auth/session"' in page and b'value="/app?x=1&amp;y=2"' in page
            assert "Неверный логин или пароль.".encode() not in page
            assert web_lifecycle("GET",login_path,{"Cookie":value})==(302,"/app?x=1&y=2",None,b"")
            assert web_lifecycle("GET","/login?next=%2F%2Ffictional.invalid",{"Cookie":value})==(302,"/",None,b"")
            assert web_lifecycle("GET",login_path,{"Cookie":"userio_web_session="+"x"*43})[0]==200
            assert web_lifecycle("POST","/auth/logout",{"Origin":"https://fictional.invalid","Cookie":value})[0]==403
            assert web_lifecycle("POST","/auth/logout",{"Cookie":value})==(302,"/login","userio_web_session=; Max-Age=0; Path=/; HttpOnly; SameSite=Lax",b"")
            # Legacy browser logout only clears its cookie; the stored session is
            # not revoked. Browser revisit without cookie displays the login.
            assert web_lifecycle("GET",login_path)[0]==200
            assert web_lifecycle("GET",login_path,{"Cookie":value})==(302,"/app?x=1&y=2",None,b"")
            static=Path(__file__).resolve().parents[1]/"src/universal_userio/static"
            assert web_lifecycle("GET","/welcome")== (200,None,None,(static/"landing.html").read_bytes())
            assert web_lifecycle("GET","/app/inbox?view=all")== (302,"/login?next=%2Fapp%2Finbox%3Fview%3Dall",None,b"")
            assert web_lifecycle("GET","/app/inbox?view=all",{"Cookie":value})==(200,None,None,(static/"index.html").read_bytes().replace(b"/assets/",b"/app-assets/"))
            assert web_lifecycle("GET","/",{"Cookie":value})==(200,None,None,(static/"index.html").read_bytes())
            for name in ("userio-onboarding.css","userio-onboarding-theme.js","index-BxuAv54N.js","index-DClPV7ZK.css","geist-latin-wght-normal-BgDaEnEv.woff2"):
                expected=(static/"assets"/name).read_bytes()
                for prefix in ("/assets/","/app-assets/"):
                    assert web_lifecycle("GET",prefix+name+"?v=1")== (200,None,None,expected)
            for path in ("/assets/../index.html","/assets/%2e%2e/index.html","/app-assets/unknown.js","/assets//userio-onboarding.css"):
                assert web_lifecycle("GET",path)[0]!=200
            def preference_post(path,payload,expected,headers=None):
                connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
                try:
                    connection.request("POST",path,json.dumps(payload),{"Content-Type":"application/json",**(headers or {"Cookie":value})})
                    r=connection.getresponse(); result=json.loads(r.read())
                    assert r.status==expected
                    return result
                finally: connection.close()
            caps="/v1/preferences/capabilities"
            send="/v1/preferences/send"
            assert preference_post(send,{"enabled":False},200)=={"send_enabled":False}
            assert preference_post(caps,{"capabilities":{"subscribe":False}},200)=={"capabilities":{"read":True,"subscribe":False,"download":True,"send":False}}
            preference_post(caps,{"capabilities":{"download":False,"foreign_owner":True}},400)
            preference_post(send,{"enabled":True},403,{"Authorization":"Bearer fictional-readonly"})
            assert preference_post(caps,{"capabilities":{"subscribe":True,"send":True}},200)=={"capabilities":{"read":True,"subscribe":True,"download":True,"send":True}}
            preference_post(send,{"enabled":False},403,{"Cookie":value,"Origin":"https://fictional.invalid"})
            reading="/v1/preferences/reading"
            assert preference_post(reading,{"auto_read":False},200)=={"auto_read":False}
            assert json.loads(web_lifecycle("GET",reading,{"Cookie":value})[3])=={"auto_read":False}
            preference_post(reading,{"auto_read":"true"},400)
            preference_post(reading,{"auto_read":True},403,{"Authorization":"Bearer fictional-readonly"})
            assert preference_post(caps,{"capabilities":{"read":False}},200)["capabilities"]["read"] is False
            assert preference_post(reading,{"auto_read":True},200)=={"auto_read":True}
            assert preference_post(caps,{"capabilities":{"read":True}},200)["capabilities"]["read"] is True
            assert json.loads(web_lifecycle("GET",reading,{"Cookie":value})[3])=={"auto_read":True}
            ai="/v1/preferences/ai"
            assert preference_post(ai,{"paused":True},200)=={"paused":True}
            assert json.loads(web_lifecycle("GET",ai,{"Cookie":value})[3])=={"paused":True}
            preference_post(ai,{"paused":False},409,{"Authorization":"Bearer fictional-stage-service"})
            preference_post(ai,{"paused":False},403,{"Authorization":"Bearer fictional-readonly"})
            preference_post(ai,{"paused":"false"},400)
            preference_post(ai,{"paused":False,"extra":True},400)
            assert json.loads(web_lifecycle("GET",ai,{"Cookie":value})[3])=={"paused":True}
            assert preference_post(ai,{"paused":False},200)=={"paused":False}
            # Actual raw direct ordinary detail (separate from MCP envelope).
            status,loc,ck,body=web_lifecycle("GET","/v1/conversations/nonexistent",{"Cookie":value})
            assert (status,loc,ck,json.loads(body))==(404,None,None,{"error":"conversation not found"})
            assert web_lifecycle("GET","/v1/conversations/nonexistent",{"Authorization":"Bearer fictional-readonly"})[0]==404
            assert web_lifecycle("GET","/v1/conversations/nonexistent",{"Authorization":"Bearer fictional-wrong"})[0] in (401,503)
            pending="/v1/drafts/pending?limit=1"
            for auth_headers in ({"Cookie":value},{"Authorization":"Bearer fictional-stage-service"},{"Authorization":"Bearer fictional-readonly"}):
                status,loc,ck,body=web_lifecycle("GET",pending,auth_headers)
                assert (status,loc,ck,json.loads(body))==(200,None,None,{"drafts":[]})
            assert preference_post(caps,{"capabilities":{"read":False}},200)["capabilities"]["read"] is False
            status,loc,ck,body=web_lifecycle("GET",pending,{"Cookie":value})
            assert (status,loc,ck,json.loads(body))==(403,None,None,{"error":"read_capability_disabled"})
            assert preference_post(caps,{"capabilities":{"read":True}},200)["capabilities"]["read"] is True
            status_path="/v1/drafts/status?conversation_id=missing&draft_id=fixture-absent"
            status,loc,ck,body=web_lifecycle("GET",status_path,{"Cookie":value})
            assert (status,loc,ck,json.loads(body))==(409,None,None,{"ok":False,"error":"conversation_not_found"})
            assert web_lifecycle("GET",status_path+"&draft_id=other",{"Cookie":value})[0]==400
            assert web_lifecycle("GET",status_path,{"Authorization":"Bearer fictional-readonly"})[0]==403
            assert preference_post(send,{"enabled":False},200)=={"send_enabled":False}
            status,loc,ck,body=web_lifecycle("GET",status_path,{"Cookie":value})
            assert (status,loc,ck,json.loads(body))==(409,None,None,{"ok":False,"error":"send_capability_disabled"})
            # Local DELETE is distinct from send: the legacy HTTP route has
            # no global send gate. Exact absent own draft remains false.
            status,loc,ck,body=web_lifecycle("DELETE","/v1/drafts/fixture-absent",{"Cookie":value})
            assert (status,loc,ck,json.loads(body))==(200,None,None,{"deleted":False})
            assert web_lifecycle("DELETE","/v1/drafts/fixture-absent",{"Authorization":"Bearer fictional-readonly"})[0]==403
            assert preference_post(send,{"enabled":True},200)=={"send_enabled":True}
            def draft_patch(payload,expected,headers=None):
                connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
                try:
                    connection.request("PATCH","/v1/drafts/fixture-absent",json.dumps(payload),{"Content-Type":"application/json",**(headers or {"Cookie":value})})
                    r=connection.getresponse(); result=json.loads(r.read())
                    assert r.status==expected
                    return result
                finally: connection.close()
            assert draft_patch({"body":"   "},400)=={"error":"draft id and body are required"}
            assert draft_patch({"body":"new body"},404)=={"error":"'draft not found'"}
            draft_patch({"body":"new body"},403,{"Authorization":"Bearer fictional-readonly"})
            assert preference_post(send,{"enabled":False},200)=={"send_enabled":False}
            assert draft_patch({"body":"new body"},404)=={"error":"'draft not found'"}
            assert preference_post(send,{"enabled":True},200)=={"send_enabled":True}
            def prepare(payload,expected,headers=None):
                connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
                try:
                    connection.request("POST","/v1/messages/prepare",json.dumps(payload),{"Content-Type":"application/json",**(headers or {"Cookie":value})})
                    r=connection.getresponse(); result=json.loads(r.read())
                    assert r.status==expected
                    return result
                finally: connection.close()
            request_id="fixture-request-0001"
            payload={"conversation_id":"fixture-chat","account_ref":"sms:fixture","text":"  fictional compose  ","request_id":request_id}
            draft=prepare(payload,202)
            assert draft["ok"] and draft["body"]=="fictional compose" and draft["status"]=="proposed" and draft["approval_required"] is True
            assert draft["draft_id"]=="draft_web_"+hashlib.sha256(("fictional-owner:"+request_id).encode()).hexdigest()
            assert prepare(payload,202)==draft
            def approve(headers,expected,body="{}"):
                connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
                try:
                    connection.request("POST","/v1/drafts/"+draft["draft_id"]+"/approve",body,{"Content-Type":"application/json",**headers})
                    r=connection.getresponse(); result=json.loads(r.read())
                    assert r.status==expected
                    return result
                finally: connection.close()
            approve({"Authorization":"Bearer fictional-readonly"},403)
            approve({"Cookie":value},400,'{"body":"unreviewed"}')
            approve({"Cookie":value},503) # no selected SMS gateway in this staged fixture
            connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
            connection.request("POST","/v1/drafts/"+draft["draft_id"]+"/reconcile-delivery",json.dumps({"confirm":False}),{"Content-Type":"application/json","Cookie":value})
            r=connection.getresponse();assert r.status==400;r.read();connection.close()
            connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
            connection.request("POST","/v1/drafts/"+draft["draft_id"]+"/reconcile-delivery",json.dumps({"confirm":True,"expected_text":draft["body"],"expected_chat_id":"fixture-chat","expected_attachments":[]}),{"Content-Type":"application/json","Cookie":value})
            r=connection.getresponse();assert r.status==503;r.read();connection.close()
            assert prepare(payload,202)==draft
            assert prepare(dict(payload,text="other body"),400)["error"]
            prepare(dict(payload,conversation_id="foreign-chat"),400)
            prepare(dict(payload,account_ref="foreign-account"),400)
            prepare(dict(payload,unknown=True),400)
            prepare(payload,403,{"Authorization":"Bearer fictional-readonly"})
            pending_result=web_lifecycle("GET","/v1/drafts/pending",{"Cookie":value})
            assert pending_result[0]==200 and [row["id"] for row in json.loads(pending_result[3])["drafts"]]==[draft["draft_id"]]
            exact_status="/v1/drafts/status?conversation_id=fixture-chat&request_id="+request_id
            observed=web_lifecycle("GET",exact_status,{"Cookie":value})
            assert observed[0]==200 and json.loads(observed[3])=={"state":"present","id":draft["draft_id"],"conversation_id":"fixture-chat","body":"fictional compose","status":"proposed","receipt":None,"attachment_upload_ids":[]}
            connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
            connection.request("PATCH","/v1/drafts/"+draft["draft_id"],json.dumps({"body":" second text "}),{"Content-Type":"application/json","Cookie":value})
            edited=connection.getresponse()
            assert edited.status==200 and json.loads(edited.read())=={"id":draft["draft_id"],"body":"second text","status":"proposed"}
            connection.close()
            assert json.loads(web_lifecycle("DELETE","/v1/drafts/"+draft["draft_id"],{"Cookie":value})[3])=={"deleted":True}
            assert json.loads(web_lifecycle("GET",exact_status,{"Cookie":value})[3])=={"state":"absent"}
            def immediate_send(headers,expected):
                connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
                try:
                    connection.request("POST","/v1/conversations/fixture-chat/send",json.dumps({"body":"fictional send","request_id":"fixture-send-000123"}),{"Content-Type":"application/json",**headers})
                    r=connection.getresponse(); result=json.loads(r.read())
                    assert r.status==expected
                    return result
                finally: connection.close()
            immediate_send({"Authorization":"Bearer fictional-stage-service"},403)
            immediate_send({"Authorization":"Bearer fictional-readonly"},403)
            # This staged fixture has no selected SMS gateway. No draft or
            # external effect may be created by an unsupported route.
            immediate_send({"Cookie":value},503)
            refused_status=web_lifecycle("GET","/v1/drafts/status?conversation_id=fixture-chat&request_id=fixture-send-000123",{"Cookie":value})
            assert refused_status[0]==200 and json.loads(refused_status[3])=={"state":"absent"}
            session_digest=hashlib.sha256(session.encode()).digest()

            def configured_get(path,expected,auth="fictional-stage-service"):
                connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
                try:
                    connection.request("GET",path,headers={"Authorization":"Bearer "+auth})
                    response=connection.getresponse(); result=json.loads(response.read())
                    assert response.status==expected and response.getheader("Cache-Control")=="no-store"
                    return result
                finally: connection.close()
            assert configured_get("/v1/preferences/capabilities",200)=={"capabilities":{"read":True,"subscribe":True,"download":True,"send":True}}
            assert [row["id"] for row in configured_get("/v1/accounts",200)["accounts"]]==["sms:fixture"]
            assert isinstance(configured_get("/v1/preferences/context",200),dict)
            configured_get("/v1/accounts",503,"fictional-wrong")

            assert [row["id"] for row in configured_get("/v1/accounts",200,issued["token"])["accounts"]]==["sms:fixture"]
            assert configured_get("/v1/preferences/capabilities",200,issued["token"])=={"capabilities":{"read":True,"subscribe":True,"download":True,"send":True}}
            assert isinstance(configured_get("/v1/preferences/context",200,issued["token"]),dict)
            connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
            connection.request("GET","/v1/accounts",headers={"Cookie":value})
            reply=connection.getresponse()
            assert reply.status==200 and [row["id"] for row in json.loads(reply.read())["accounts"]]==["sms:fixture"]
            connection.close()

            issued_digest=hashlib.sha256(issued["token"].encode()).digest()
            health=http.client.HTTPConnection("127.0.0.1",port,timeout=3)
            health.request("GET","/readyz")
            assert health.getresponse().status == 503
            health.close()
        finally:
            process.terminate()
            try: _, err = process.communicate(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill(); _, err=process.communicate()
        assert process.returncode == 0, err.decode(errors="replace")
        candidate=stage / "native-writer-restore.sqlite3"
        with sqlite3.connect(f"{candidate.as_uri()}?mode=ro",uri=True) as db:
            assert db.execute("SELECT enabled,threshold FROM workspace_triage_settings WHERE user_id='fictional-owner'").fetchone()==(0,0.55)
            assert db.execute("PRAGMA user_version").fetchone()==(1,)
            assert db.execute("SELECT user_id,kind,token_type,scope,revoked_at,expires_at FROM api_tokens WHERE token_hash=?",(issued_digest,)).fetchall()==[("fictional-owner","personal","access",None,None,None)]
            assert db.execute("SELECT COUNT(*) FROM api_tokens").fetchone()==(3,)
            assert db.execute("SELECT user_id FROM oauth_sessions WHERE session_hash=?",(session_digest,)).fetchall()==[("fictional-owner",)]
            assert db.execute("SELECT COUNT(*) FROM oauth_sessions").fetchone()==(1,)
        db.close()
        assert hashlib.sha256(backup.read_bytes()).hexdigest()==digest
        assert not (root/"must-not-open.sqlite3").exists()
        check_sms_acceptance(candidate_binary, root, backup, intent)


def check_sms_acceptance(binary, root, original, original_intent):
    # The explicit local isolated worker acceptance is separate from the
    # ordinary stage-only listener. No production gateway or secret.
    import http.server
    import http.client
    import threading
    import urllib.parse
    import time
    from queue import Queue
    dirs=[root/name for name in ("sms-source","sms-prior","sms-prior-evidence","sms-stage","sms-evidence")]
    for directory in dirs:directory.mkdir(mode=0o700)
    source,prior,prior_evidence,stage,evidence=dirs
    backup=source/"closed-backup.sqlite3"
    shutil.copyfile(original,backup);backup.chmod(0o600)
    with sqlite3.connect(backup) as db:
        db.execute("DELETE FROM provider_accounts WHERE user_id='fictional-owner'")
        db.execute("INSERT INTO provider_accounts VALUES('fictional-owner','sms','sms','Fictional native SMS',1,1,'sms-native:default',1)")
        db.execute("INSERT INTO user_preferences VALUES('fictional-owner','auto_read','false',1)")
        db.executescript("CREATE TABLE legacy_default_account_enrollments(user_id TEXT NOT NULL,provider TEXT NOT NULL CHECK(provider IN ('sms','chatgpt')),PRIMARY KEY(user_id,provider));INSERT INTO legacy_default_account_enrollments VALUES('fictional-owner','sms');")
    db.close()
    digest=hashlib.sha256(backup.read_bytes()).hexdigest()
    rehearsal=subprocess.run([str(binary),"--rehearse-staged-writer",str(backup),digest,str(prior),str(prior_evidence)],capture_output=True,timeout=60,check=True)
    observed=Queue()
    class Gateway(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            if self.headers.get("Authorization")!="Bearer fictional-sms-gateway":
                self.send_error(403);return
            query=urllib.parse.parse_qs(urllib.parse.urlsplit(self.path).query)
            assert urllib.parse.urlsplit(self.path).path=="/v1/history"
            after=int(query["after_id"][0])
            observed.put(after)
            rows=[] if after else [{"id":"sms-native:1","direction":"incoming","contact_number":"+15550000001","body":"fictional incoming SMS","receivedAt":"2026-01-01T00:00:00Z"}]
            data=json.dumps({"messages":rows,"next_after_id":1,"snapshot_id":1,"has_more":False,"pending_ids":[]}).encode()
            self.send_response(200);self.send_header("Content-Length",str(len(data)));self.end_headers();self.wfile.write(data)
        def log_message(self,*args):pass
    with http.server.ThreadingHTTPServer(("127.0.0.1",0),Gateway) as gateway:
        thread=threading.Thread(target=gateway.serve_forever,daemon=True);thread.start()
        endpoint=f"http://127.0.0.1:{gateway.server_port}"
        data=json.loads(original_intent.read_text())
        data.update(source_backup_sha256=digest,prior_stage_backup_sha256=hashlib.sha256((prior_evidence/"backup-1.sqlite3").read_bytes()).hexdigest(),rehearsal_sha256=hashlib.sha256(rehearsal.stdout).hexdigest(),original_schema_marker=json.loads(rehearsal.stdout)["schema_marker"],sms_acceptance_endpoint=endpoint)
        intent=evidence/"activation-intent.json";intent.write_text(json.dumps(data));intent.chmod(0o600)
        process=subprocess.Popen([str(binary),"--serve-staged-writer",str(backup),digest,str(stage),str(evidence),hashlib.sha256(intent.read_bytes()).hexdigest(),"--port","0"],stdout=subprocess.PIPE,stderr=subprocess.PIPE,env={**os.environ,"USERIO_API_TOKEN":"fictional-stage-service","USERIO_INBOUND_CONNECTORS":"[]","USERIO_SMS_GATEWAY_URL":endpoint,"USERIO_SMS_GATEWAY_TOKEN":"fictional-sms-gateway","USERIO_SMS_POLL_INTERVAL_SECONDS":"0.1"})
        try:
            assert observed.get(timeout=30)==0
            assert observed.get(timeout=10)==1 # only actual durable cursor can select next page
            line=process.stdout.readline().decode().strip()
            assert line.startswith("USERIO_NATIVE_LISTEN=127.0.0.1:")
            port=int(line.rsplit(":",1)[1])
            cid="conv_"+hashlib.sha256(b"fictional-owner\0sms:+15550000001").hexdigest()[:24]
            def read(automatic,message,expected,auth="fictional-stage-service"):
                connection=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
                try:
                    connection.request("POST","/v1/conversations/"+cid+"/read",json.dumps({"message_id":message,"automatic":automatic}),{"Content-Type":"application/json","Authorization":"Bearer "+auth})
                    response=connection.getresponse();result=json.loads(response.read())
                    assert response.status==expected
                    return result
                finally:connection.close()
            assert read(True,"sms-native:1",200)=={"changed":0,"skipped":"stealth","provider_acknowledged":False}
            read(False,"foreign",400)
            read(False,"sms-native:1",403,"fictional-readonly")
            assert read(False,"sms-native:1",200)=={"changed":1,"provider_acknowledged":False}
            assert read(False,"sms-native:1",200)=={"changed":0,"provider_acknowledged":False}
        finally:
            process.terminate()
            try: _,err=process.communicate(timeout=10)
            except subprocess.TimeoutExpired:process.kill();_,err=process.communicate()
            gateway.shutdown();thread.join(timeout=3)
        assert process.returncode==0,err.decode(errors="replace")
    receipt=json.loads((evidence/"activated-stage-receipt.json").read_text())
    assert receipt["production_ready"] is False
    with sqlite3.connect(stage/"native-writer-restore.sqlite3") as db:
        assert db.execute("SELECT COUNT(*) FROM messages WHERE user_id='fictional-owner' AND source='sms' AND message_id='sms-native:1' AND body='fictional incoming SMS' AND seen_at IS NOT NULL AND COALESCE(provider_read,0)=0").fetchone()==(1,)
        position=db.execute("SELECT value FROM user_preferences WHERE user_id='fictional-owner' AND key='source_cursor:sms-native-history:sms'").fetchone()[0]
        assert json.loads(position)["after_id"]==1
    assert hashlib.sha256(backup.read_bytes()).hexdigest()==digest


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", required=True, type=Path)
    binary=parser.parse_args().binary.resolve()
    check(binary)
    check_activated_primary(binary)
