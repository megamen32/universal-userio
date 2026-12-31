"""Actual immutable native image candidate on a separate restored stage.

No legacy role is stopped and no live ingress or shared database is mounted.
The release controller holds the existing backend release lock; this local
candidate receipt never substitutes for the full-runtime acceptance.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

if __package__:
    from . import runtime_release
    from .native_writer_cutover import (HEX40, HEX64, NATIVE_GID, NATIVE_UID, plan_from_baseline,
        _activation_intent, _checked_rehearsal, _inspect_artifact_shape, _pinned_native_binary,
        _private_directory, _private_small_json, _selected_rehearsal_path, _write_private_receipt)
else:
    import runtime_release
    from native_writer_cutover import (HEX40, HEX64, NATIVE_GID, NATIVE_UID, plan_from_baseline,
        _activation_intent, _checked_rehearsal, _inspect_artifact_shape, _pinned_native_binary,
        _private_directory, _private_small_json, _selected_rehearsal_path, _write_private_receipt)

IMAGE_ROOT="/opt/universal-userio/native-core-source"
OWNER=(NATIVE_UID,NATIVE_GID)
AUTH_FIELDS=("USERIO_API_TOKEN","USERIO_TRUSTED_PROXY_TOKEN","USERIO_AUTO_ACCOUNT_HOSTS","USERIO_INBOUND_CONNECTORS",
             "USERIO_SQLITE_BUSY_TIMEOUT_MS","USERIO_SQLITE_WAL_AUTOCHECKPOINT_PAGES","USERIO_SQLITE_JOURNAL_SIZE_LIMIT_BYTES")


def _overlap(first, second):
    return first.is_relative_to(second) or second.is_relative_to(first)


def candidate_create_command(*,image_id,revision,backup,backup_sha256,stage_directory,evidence_directory,intent_sha256,live_mount,port):
    if (not isinstance(image_id,str) or not image_id.startswith("sha256:") or not HEX64.fullmatch(image_id[7:])
            or not HEX40.fullmatch(revision) or not HEX64.fullmatch(backup_sha256) or not HEX64.fullmatch(intent_sha256)
            or type(port) is not int or port!=0):
        raise RuntimeError("immutable image, exact digests and ephemeral loopback port required")
    backup,stage_directory,evidence_directory=(_selected_rehearsal_path(p,live_mount) for p in (backup,stage_directory,evidence_directory))
    directories=(backup.parent,stage_directory,evidence_directory)
    if any(_overlap(a,b) for i,a in enumerate(directories) for b in directories[i+1:]):
        raise RuntimeError("candidate stage directories overlap")
    if any("," in str(path) or "\n" in str(path) or "\x00" in str(path) for path in (*directories,backup)):
        raise RuntimeError("ambiguous candidate mount path")
    name="userio-native-stage-"+revision[:12]
    args=["docker","create","--name",name,"--network","host","--read-only","--cap-drop","ALL",
          "--security-opt","no-new-privileges","--user",f"{NATIVE_UID}:{NATIVE_GID}","--restart","no",
          "--tmpfs","/tmp:rw,noexec,nosuid,nodev,size=16m","--env","USERIO_API_TOKEN"]
    for key in AUTH_FIELDS[1:]:
        if key in os.environ: args.extend(("--env",key))
    for path,destination,read_only in ((backup.parent,"/stage-input",True),(stage_directory,"/stage-db",False),
                                       (evidence_directory,"/stage-evidence",False)):
        args.extend(("--mount",f"type=bind,src={path},dst={destination}"+(",readonly" if read_only else "")))
    return args+[image_id,"--serve-staged-writer",f"/stage-input/{backup.name}",backup_sha256,
                 "/stage-db","/stage-evidence",intent_sha256,"--port",str(port)]


def verify_source_manifest(raw,expected):
    found={}
    for line in raw.splitlines():
        digest,separator,path=line.partition("  ")
        if not separator or not HEX64.fullmatch(digest) or path in found:
            raise RuntimeError("native image source manifest malformed")
        found[path]=digest
    if not expected or found!=expected:
        raise RuntimeError("native image source closure differs from immutable revision")


def _run(argv,*,timeout=30):
    result=subprocess.run(argv,capture_output=True,timeout=timeout,check=False,text=True)
    if result.returncode or len(result.stdout)>4*1024*1024:
        raise RuntimeError("native candidate operation refused or outcome unknown")
    return result.stdout


def _inspect(*args):
    rows=json.loads(_run(["docker","inspect",*args]))
    if not isinstance(rows,list) or len(rows)!=len(args) or not all(isinstance(row,dict) for row in rows):
        raise RuntimeError("native candidate Docker identity unavailable")
    return rows


def _current_roles(plan):
    backend,voice=_inspect("userio-backend","userio-voice")
    actual=plan_from_baseline({"backend":backend,"others":{"userio-voice":voice}},
                              expected_container=plan.backend_id,target_revision=plan.revision)
    if actual!=plan:
        raise RuntimeError("legacy writer roles changed")
    return actual


def _check_stage_unmounted(directories):
    ids=_run(["docker","ps","-aq","--no-trunc"]).splitlines()
    if len(ids)>512 or not all(HEX64.fullmatch(value) for value in ids):
        raise RuntimeError("candidate mount inventory unavailable")
    # Include stopped containers: a later restart must never share these paths.
    for offset in range(0,len(ids),32):
        for row in _inspect(*ids[offset:offset+32]):
            mounts=row.get("Mounts")
            if not isinstance(mounts,list):
                raise RuntimeError("candidate mount inventory unavailable")
            for mount in mounts:
                source=mount.get("Source")
                if mount.get("Type")=="tmpfs" and not source:
                    continue
                if mount.get("Type") not in ("bind","volume") or not isinstance(source,str) or not source.startswith("/"):
                    raise RuntimeError("candidate mount inventory unavailable")
                actual=Path(source).resolve(strict=False)
                if any(_overlap(actual,path) for path in directories):
                    raise RuntimeError("candidate stage already mounted by another container")


def _source_target(path):
    if path.startswith("rust/userio-core/") and runtime_release.native_core_source(path):
        return IMAGE_ROOT+"/"+path
    if path.startswith("rust/") and runtime_release.native_server_source(path):
        return IMAGE_ROOT+"/"+path
    if path.startswith("connectors/telegram-grammers/"):
        relative=path.removeprefix("connectors/telegram-grammers/")
        if relative in ("Cargo.toml","Cargo.lock") or relative.startswith("src/"):
            return "/opt/userio-telegram-grammers/"+relative
    return None


def _expected_image_sources(repo,revision,git_argv):
    if _run(git_argv(repo,"cat-file","-t",revision)).strip()!="commit":
        raise RuntimeError("exact native source commit unavailable")
    _run(git_argv(repo,"merge-base","--is-ancestor",revision,"origin/main"))
    names=_run(git_argv(repo,"ls-tree","-r","--name-only",revision,"--","rust/userio-native-server",
        "rust/userio-read-store","rust/userio-provider-http","rust/userio-max-adapter","rust/userio-core",
        "connectors/telegram-grammers")).splitlines()
    expected={}
    for path in names:
        target=_source_target(path)
        if target is not None:
            data=subprocess.check_output(git_argv(repo,"show",revision+":"+path),timeout=15)
            expected[target]=hashlib.sha256(data).hexdigest()
    return expected


def _verify_image(image_id,revision,binary_sha256,repo,git_argv):
    rows=json.loads(_run(["docker","image","inspect",image_id]))
    if not isinstance(rows,list) or len(rows)!=1:
        raise RuntimeError("immutable native image unavailable")
    image=rows[0];config=image.get("Config") or {}
    if (image.get("Id")!=image_id or config.get("User")!=f"{NATIVE_UID}:{NATIVE_GID}"
            or config.get("Entrypoint")!=["/usr/local/bin/userio-native-server"]):
        raise RuntimeError("native image entrypoint or identity mismatch")
    expected=_expected_image_sources(repo,revision,git_argv)
    container=_run(["docker","create","--network","none","--read-only","--cap-drop","ALL",
                    "--security-opt","no-new-privileges",image_id,"--check-audited-writer-sqlite"]).strip()
    if not HEX64.fullmatch(container):
        raise RuntimeError("native image verification container outcome unknown")
    try:
        # Inspect actual immutable image bytes first; only the harmless
        # exact compiled SQLite diagnostic below is allowed to start it.
        with tempfile.TemporaryDirectory(prefix="userio-native-image-proof-") as raw:
            root=Path(raw)
            binary,manifest,sources=(root/name for name in ("native-server","sqlite-manifest.txt","sources.sha256"))
            for origin,target in (("/usr/local/bin/userio-native-server",binary),
                (IMAGE_ROOT+"/native-writer-sqlite-manifest.txt",manifest),
                (IMAGE_ROOT+"/native-server-sources.sha256",sources)):
                _run(["docker","cp",container+":"+origin,str(target)],timeout=60)
            with _pinned_native_binary(binary,manifest,binary_sha256):
                if sources.stat().st_size>1024*1024:
                    raise RuntimeError("native source manifest size refused")
                verify_source_manifest(sources.read_text(),expected)
        if _run(["docker","start","-a",container],timeout=30).strip()!="AUDITED_WRITER_SQLITE=compatible":
            raise RuntimeError("actual native image SQLite diagnostic refused")
        _run(["docker","run","--rm","--network","none","--read-only","--cap-drop","ALL",
              "--security-opt","no-new-privileges","--entrypoint","/usr/bin/sha256sum",image_id,
              "-c",IMAGE_ROOT+"/native-server-sources.sha256"],timeout=60)
    finally:
        _run(["docker","rm",container])


def _verify_candidate_container(row,container,image_id,command,directories):
    config=row.get("Config") or {};host=row.get("HostConfig") or {}
    if (row.get("Id")!=container or row.get("Image")!=image_id or not row.get("State",{}).get("Running")
            or config.get("User")!=f"{NATIVE_UID}:{NATIVE_GID}"
            or config.get("Entrypoint")!=["/usr/local/bin/userio-native-server"] or config.get("Cmd")!=command[-8:]
            or host.get("NetworkMode")!="host" or not host.get("ReadonlyRootfs")
            or "ALL" not in (host.get("CapDrop") or []) or host.get("Privileged")
            or host.get("CapAdd") or host.get("Devices")
            or not any(v in ("no-new-privileges","no-new-privileges:true") for v in (host.get("SecurityOpt") or []))
            or (host.get("RestartPolicy") or {}).get("Name") not in ("no","")):
        raise RuntimeError("native candidate container custody changed")
    expected={(str(path),destination,not readonly) for path,destination,readonly in
              zip(directories,("/stage-input","/stage-db","/stage-evidence"),(True,False,False))}
    mounts=row.get("Mounts",[])
    if not isinstance(mounts,list) or any(m.get("Type")!="bind" and not (
            m.get("Type")=="tmpfs" and m.get("Destination")=="/tmp" and not m.get("Source")) for m in mounts):
        raise RuntimeError("native candidate carries unexpected mount type")
    actual={(m.get("Source"),m.get("Destination"),m.get("RW")) for m in mounts if m.get("Type")=="bind"}
    if actual!=expected:
        raise RuntimeError("native candidate carries unexpected bind mount")


def _candidate_port(container):
    raw=_run(["docker","logs","--tail","20",container])
    matched=re.findall(r"^USERIO_NATIVE_LISTEN=127\.0\.0\.1:(\d+)$",raw,re.M)
    if len(matched)!=1 or not 1<=int(matched[0])<=65535:
        return None
    return int(matched[0])


def _probe_stage(port):
    for path,status in (("/healthz",200),("/readyz",503)):
        request=urllib.request.Request(f"http://127.0.0.1:{port}{path}",headers={"Accept":"application/json"})
        opener=urllib.request.build_opener(urllib.request.ProxyHandler({}))
        try:
            with opener.open(request,timeout=3) as response:
                observed=response.status
        except urllib.error.HTTPError as error:
            observed=error.code
            error.close()
        if observed!=status:
            raise RuntimeError("native candidate staged readiness contract changed")


def publish_native_stage_candidate(plan,*,repo,git_argv,image_id,binary_sha256,backup,backup_sha256,stage_directory,
                                   evidence_directory,rehearsal_evidence_directory,publish_receipt_directory):
    """Run only under the existing root release lock, never live cutover."""
    if os.geteuid()!=0 or not os.environ.get("USERIO_API_TOKEN","").strip():
        raise RuntimeError("root operator and selected stage authentication required")
    backup,stage_directory,evidence_directory,prior,publish=(
        _selected_rehearsal_path(p,plan.shared_mount) for p in
        (backup,stage_directory,evidence_directory,rehearsal_evidence_directory,publish_receipt_directory))
    directories=(backup.parent,stage_directory,evidence_directory)
    identities=[_private_directory(p,owner=OWNER) for p in (*directories,prior)]
    if len(set(identities))!=4 or any(stage_directory.iterdir()) or any(evidence_directory.iterdir()):
        raise RuntimeError("fresh isolated UID stage required")
    _private_directory(publish,owner=(0,0))
    if any(publish.iterdir()):
        raise RuntimeError("fresh protected publication evidence required")
    original=_inspect_artifact_shape(backup,owner=OWNER)
    if original.digest!=backup_sha256 or original.size>64*1024*1024:
        raise RuntimeError("closed staged backup mismatch")
    rehearsal,rehearsal_digest,prior_backup=_checked_rehearsal(plan,prior,original,binary_sha256,backup_sha256,owner=OWNER)
    # Validate all user-selected arguments before any Docker mutation.
    candidate_create_command(image_id=image_id,revision=plan.revision,backup=backup,backup_sha256=backup_sha256,
        stage_directory=stage_directory,evidence_directory=evidence_directory,intent_sha256="0"*64,
        live_mount=plan.shared_mount,port=0)
    _current_roles(plan)
    _check_stage_unmounted(directories)
    _verify_image(image_id,plan.revision,binary_sha256,repo,git_argv)
    _current_roles(plan)
    _check_stage_unmounted(directories)
    if _inspect_artifact_shape(backup,owner=OWNER)!=original:
        raise RuntimeError("closed staged backup changed")
    intent=_activation_intent(plan,rehearsal,rehearsal_digest,prior_backup,binary_sha256,backup_sha256)
    intent_digest=_write_private_receipt(evidence_directory,"activation-intent.json",intent,owner=OWNER)
    command=candidate_create_command(image_id=image_id,revision=plan.revision,backup=backup,backup_sha256=backup_sha256,
        stage_directory=stage_directory,evidence_directory=evidence_directory,intent_sha256=intent_digest,
        live_mount=plan.shared_mount,port=0)
    planned={"status":"stage_create_intent","revision":plan.revision,"image_id":image_id,
             "binary_sha256":binary_sha256,"source_backup_sha256":backup_sha256,"activation_intent_sha256":intent_digest}
    _write_private_receipt(publish,"candidate-create-intent.json",planned)
    container=_run(command,timeout=60).strip()
    if not HEX64.fullmatch(container):
        raise RuntimeError("native candidate create outcome unknown; preserve artifacts")
    _write_private_receipt(publish,"candidate-start-intent.json",{**planned,"container_id":container})
    # One start only. After an attempted start preserve both original and
    # candidate; never restart the legacy DB or blindly replay.
    _run(["docker","start",container],timeout=60)
    deadline=time.monotonic()+90
    while time.monotonic()<deadline:
        row=_inspect(container)[0]
        _verify_candidate_container(row,container,image_id,command,directories)
        receipt_path=evidence_directory/"activated-stage-receipt.json"
        port=_candidate_port(container)
        if port is not None and receipt_path.is_file():
            observed,receipt_digest=_private_small_json(receipt_path,owner=OWNER,with_digest=True)
            if (not isinstance(observed,dict) or observed.get("status")!="staged_writer_activated"
                    or observed.get("runtime_activation")!="stage_only" or observed.get("production_ready") is not False
                    or observed.get("revision")!=plan.revision or observed.get("binary_sha256")!=binary_sha256
                    or observed.get("source_backup_sha256")!=backup_sha256 or observed.get("activation_intent_sha256")!=intent_digest
                    or observed.get("rehearsal_sha256")!=rehearsal_digest
                    or observed.get("backend_id")!=plan.backend_id or observed.get("voice_id")!=plan.voice_id):
                raise RuntimeError("native candidate activated-stage receipt mismatch")
            _probe_stage(port)
            _current_roles(plan)
            _verify_candidate_container(_inspect(container)[0],container,image_id,command,directories)
            report={**planned,"status":"stage_candidate_running","container_id":container,"loopback_port":port,
                    "activated_receipt_sha256":receipt_digest,"runtime_activation":"stage_only","production_ready":False}
            _write_private_receipt(publish,"candidate-receipt.json",report)
            return report
        time.sleep(0.25)
    raise RuntimeError("native candidate activation outcome unknown; preserve candidate and original")
