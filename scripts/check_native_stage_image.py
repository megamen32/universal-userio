"""Hosted synthetic readonly native image stage, actual image UID, no network."""
import hashlib
import http.client
import io
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import tempfile
import time

from native_writer_cutover import (NATIVE_UID,NATIVE_GID,_activation_intent,_inspect_artifact_shape,
    _private_small_json,_validate_stage_backup,_write_private_receipt,plan_from_baseline)

OWNER=(NATIVE_UID,NATIVE_GID)


def command(*args, timeout=30):
    return subprocess.check_output(args,timeout=timeout)


def request(container,port,method,path,payload=None):
    value=json.dumps(payload,separators=(",",":")) if payload else ""
    wire=(f"{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n"
          "Authorization: Bearer fictional-native-stage\r\nSec-Fetch-Site: same-origin\r\n")
    if payload is not None:
        wire+=f"Content-Type: application/json\r\nContent-Length: {len(value.encode())}\r\n"
    wire+="\r\n"+value
    raw=subprocess.run(["docker","exec","-i",container,"/bin/bash","-euc",
        'exec 3<>/dev/tcp/127.0.0.1/"$1"; cat >&3; cat <&3',"_",str(port)],
        input=wire.encode(),capture_output=True,timeout=8,check=True).stdout
    class FixtureSocket:
        def makefile(self,*args,**kwargs): return io.BytesIO(raw)
    response=http.client.HTTPResponse(FixtureSocket()); response.begin()
    assert response.getheader("Cache-Control")=="no-store" and response.getheader("Access-Control-Allow-Origin") is None
    return response.status,json.loads(response.read(16385))


def check(image):
    if os.geteuid()!=0: raise RuntimeError("hosted fixture requires root only for UID ownership")
    with tempfile.TemporaryDirectory(prefix="userio-native-image-stage-") as raw:
        root=Path(raw)
        source,prior_stage,prior,stage,evidence=[root/n for n in ("source","prior-stage","prior","stage","evidence")]
        for d in (source,prior_stage,prior,stage,evidence):
            d.mkdir(mode=0o700);os.chown(d,*OWNER)
        backup=source/"backup.sqlite"
        with sqlite3.connect(backup) as db:
            db.executescript("""
            CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT UNIQUE NOT NULL COLLATE NOCASE,
                password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
                role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL,auth_kind TEXT NOT NULL DEFAULT 'password');
            CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
            CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL,
                PRIMARY KEY(user_id,key));
            INSERT INTO users VALUES('fictional-owner','fixture',X'01',X'02',1,'owner',1,1,'password');
            INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
            INSERT INTO user_preferences VALUES('fictional-owner','capability:read','1',1);
            """)
        db.close();backup.chmod(0o600);os.chown(backup,*OWNER)
        source_shape=_inspect_artifact_shape(backup,owner=OWNER)
        binary_digest=command("docker","run","--rm","--network","none","--read-only","--cap-drop","ALL",
            "--entrypoint","/usr/bin/sha256sum",image,"/usr/local/bin/userio-native-server").decode().split()[0]
        common=["--network","none","--read-only","--cap-drop","ALL","--security-opt","no-new-privileges",
                "--mount",f"type=bind,src={source},dst=/stage-input,readonly"]
        rehearsal=json.loads(command("docker","run","--rm",*common,
            "--mount",f"type=bind,src={prior_stage},dst=/stage-db",
            "--mount",f"type=bind,src={prior},dst=/stage-evidence",
            image,"--rehearse-staged-writer","/stage-input/backup.sqlite",source_shape.digest,
            "/stage-db","/stage-evidence",timeout=75))
        assert rehearsal["status"]=="incomplete" and rehearsal["missing"]==["WritableCustody"]
        backed=_validate_stage_backup(prior,None,owner=OWNER)
        backend,voice,revision="a"*64,"b"*64,"c"*40
        def container(role,identity):
            return {"Name":"/"+role,"Id":identity,"Image":"sha256:"+"d"*64,"State":{"Running":True},
                    "Mounts":[{"Type":"bind","Source":"/fictional/live-volume","Destination":"/var/lib/universal-userio","RW":True}]}
        plan=plan_from_baseline({"backend":container("userio-backend",backend),
            "others":{"userio-voice":container("userio-voice",voice)}},expected_container=backend,target_revision=revision)
        report={"status":"rehearsed_only","runtime_activation":"unavailable","revision":revision,
            "backend_id":backend,"voice_id":voice,"binary_sha256":binary_digest,"source_backup_sha256":source_shape.digest,
            "stage_backup_sha256":backed.digest,"schema_marker":rehearsal["schema_marker"],"missing":rehearsal["missing"]}
        rehearsal_sha=_write_private_receipt(prior,"rehearsal-receipt.json",report,owner=OWNER)
        intent=_activation_intent(plan,report,rehearsal_sha,backed,binary_digest,source_shape.digest)
        intent_digest=_write_private_receipt(evidence,"activation-intent.json",intent,owner=OWNER)
        candidate=command("docker","run","-d",*common,
            "--mount",f"type=bind,src={stage},dst=/stage-db",
            "--mount",f"type=bind,src={evidence},dst=/stage-evidence",
            "-e","USERIO_API_TOKEN=fictional-native-stage","-e","USERIO_INBOUND_CONNECTORS=[]",
            image,"--serve-staged-writer","/stage-input/backup.sqlite",source_shape.digest,
            "/stage-db","/stage-evidence",intent_digest,"--port","0").decode().strip()
        assert re.fullmatch(r"[a-f0-9]{64}",candidate)
        try:
            deadline=time.monotonic()+60
            port=None
            while time.monotonic()<deadline:
                logs=command("docker","logs",candidate).decode()
                match=re.search(r"^USERIO_NATIVE_LISTEN=127\.0\.0\.1:(\d+)$",logs,re.M)
                if match: port=int(match.group(1));break
                assert command("docker","inspect","--format","{{.State.Running}}",candidate).strip()==b"true"
                time.sleep(0.25)
            assert port is not None
            receipt=_private_small_json(evidence/"activated-stage-receipt.json",owner=OWNER)
            assert receipt["status"]=="staged_writer_activated" and receipt["production_ready"] is False
            assert receipt["activation_intent_sha256"]==intent_digest and receipt["schema_marker"]==1
            def rpc(name,args):
                return {"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":name,"arguments":args}}
            status,reply=request(candidate,port,"POST","/mcp",rpc("userio.workspace.triage.set",{"enabled":False}))
            assert status==200 and reply["result"]["structuredContent"]["ok"]
            status,reply=request(candidate,port,"POST","/mcp",rpc("userio.workspace.triage.get",{}))
            assert status==200 and reply["result"]["structuredContent"]["settings"]["enabled"] is False
            assert request(candidate,port,"GET","/readyz")[0]==503
        finally:
            command("docker","stop","--time","5",candidate)
            command("docker","rm",candidate)
        assert _inspect_artifact_shape(backup,owner=OWNER)==source_shape
        db=sqlite3.connect(f"{(stage/'native-writer-restore.sqlite3').as_uri()}?mode=ro",uri=True)
        try:
            assert db.execute("SELECT enabled FROM workspace_triage_settings WHERE user_id='fictional-owner'").fetchone()==(0,)
        finally: db.close()


if __name__=="__main__":
    check(sys.argv[1])
