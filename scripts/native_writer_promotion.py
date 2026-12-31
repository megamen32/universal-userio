"""Actual exclusive legacy writer fence for the future native cutover.

This is not a production-ready publisher. The current stage-only image
cannot pass full-candidate preflight and no production switch is reachable.
"""
import os
from pathlib import Path
import re
import time
import http.client
import json

if __package__:
    from . import native_writer_cutover as cutover, native_writer_candidate as candidate
    from . import voice_container
else:
    import native_writer_cutover as cutover
    import native_writer_candidate as candidate
    import voice_container


def reject_open_legacy_writer(path, *, proc=Path("/proc")):
    """Actual inode-bound host FD observation; no process contents or env."""
    source = path.stat()
    identity = (source.st_dev, source.st_ino)
    try:
        # A disappearing process/descriptor is harmless, any surviving
        # unobservable entry is a refusal, not evidence of exclusivity.
        with os.scandir(proc) as processes:
            for process in processes:
                if not process.name.isascii() or not process.name.isdigit():
                    continue
                fd_dir = Path(process.path)/"fd"
                try:
                    with os.scandir(fd_dir) as entries:
                        for entry in entries:
                            if not entry.name.isascii() or not entry.name.isdigit():
                                raise RuntimeError("invalid legacy writer descriptor inventory")
                            try:
                                observed = os.stat(entry.path)
                                if (observed.st_dev,observed.st_ino)!=identity:
                                    continue
                                info = Path(process.path)/"fdinfo"/entry.name
                                with info.open("r") as stream:
                                    lines = stream.read(4097).splitlines()
                                flags = [line.split(":",1)[1].strip() for line in lines if line.startswith("flags:")]
                                if len(flags)!=1 or not re.fullmatch(r"[0-7]+",flags[0]):
                                    raise RuntimeError("legacy writer descriptor flags unavailable")
                                if int(flags[0],8) & os.O_ACCMODE != os.O_RDONLY:
                                    raise RuntimeError("another open legacy SQLite writer remains")
                            except FileNotFoundError:
                                # Reobserve the exact entry before accepting
                                # that the descriptor really disappeared.
                                if os.path.lexists(entry.path):
                                    raise RuntimeError("legacy descriptor observation changed")
                except FileNotFoundError:
                    if Path(process.path).exists():
                        raise RuntimeError("legacy process descriptor inventory changed")
    except OSError as error:
        raise RuntimeError("legacy writer descriptor inventory unavailable") from error


def _current_roles(plan, inspect, *, backend_running, voice_running):
    rows = inspect("userio-backend","userio-voice")
    if len(rows)!=2:
        raise RuntimeError("legacy role inventory unavailable")
    backend, voice = rows
    if (cutover._container(backend,"userio-backend",running=backend_running)
            != (plan.backend_id,plan.backend_image,plan.shared_mount)
            or cutover._container(voice,"userio-voice",running=voice_running)
            != (plan.voice_id,plan.voice_image,plan.shared_mount)):
        raise RuntimeError("legacy role identity or shared source changed")
    return backend,voice


def _voice_runtime_mount(voice):
    directory = voice_container.RUNTIME_DIR
    matches = [m for m in voice["Mounts"] if m.get("Destination")==str(directory)]
    if (len(matches)!=1 or matches[0].get("Type")!="bind" or matches[0].get("Source")!=str(directory)
            or matches[0].get("RW") is not True):
        raise RuntimeError("legacy voice maintenance socket is not the selected host mount")


def _no_other_writable_mount(plan, inspect, run):
    source = Path(plan.shared_mount)
    ids = run(["docker","ps","-q","--no-trunc"]).splitlines()
    if len(ids)>512 or len(ids)!=len(set(ids)) or not all(cutover.HEX64.fullmatch(i) for i in ids):
        raise RuntimeError("running writer mount inventory unavailable")
    for offset in range(0,len(ids),32):
        rows = inspect(*ids[offset:offset+32])
        if len(rows)!=len(ids[offset:offset+32]):
            raise RuntimeError("running writer mount inventory incomplete")
        for row in rows:
            if row["Id"] in (plan.backend_id,plan.voice_id) or row.get("State",{}).get("Running") is not True:
                raise RuntimeError("legacy writer role restarted during freeze")
            mounts = row.get("Mounts")
            if not isinstance(mounts,list):
                raise RuntimeError("running writer mount inventory unavailable")
            for mount in mounts:
                if mount.get("Type")=="tmpfs" and not mount.get("Source"):
                    continue
                path = mount.get("Source")
                if (mount.get("Type") not in ("bind","volume") or not isinstance(path,str)
                        or not path.startswith("/") or type(mount.get("RW")) is not bool):
                    raise RuntimeError("running writer mount identity unavailable")
                if mount["RW"] and candidate._overlap(Path(path).resolve(strict=False),source):
                    raise RuntimeError("another writable legacy storage mount remains")


def _legacy_health(run):
    for container, config in (("userio-backend","processes.json"),("userio-voice","voice.json")):
        deadline = time.monotonic()+90
        while True:
            try:
                run(["docker","exec",container,"python","-m","universal_userio.container_runtime",
                     "--config","/etc/userio-containers/"+config,"--health"],timeout=25)
                break
            except RuntimeError:
                if time.monotonic()>=deadline:
                    raise RuntimeError("legacy role health did not recover") from None
                time.sleep(1)


class LegacyFrozenFence:
    """One real drain/stop/freeze operation; no candidate or ingress grant.

    Production composition supplies the existing root release lock and idle
    admission operator. Injected effects are used only by synthetic fixtures.
    """
    def __init__(self, plan, receipts, *, idle, inspect=candidate._inspect, run=candidate._run,
                 maintenance=None, writer_check=reject_open_legacy_writer, health=None):
        self.plan = plan
        self.receipts = cutover._selected_rehearsal_path(receipts,plan.shared_mount)
        self.idle = idle
        self.inspect = inspect
        self.run = run
        self.maintenance = maintenance or (lambda action:voice_container.maintenance_request(action,voice_container.RUNTIME_DIR))
        self.writer_check = writer_check
        self.health = health or (lambda:_legacy_health(run))
        self.frozen = None
        self.candidate_attempted = False

    def _roles(self, backend, voice):
        return _current_roles(self.plan,self.inspect,backend_running=backend,voice_running=voice)

    def verify_exclusive(self):
        self._roles(False,False)
        _no_other_writable_mount(self.plan,self.inspect,self.run)
        self.writer_check(cutover._frozen_source(self.plan))
        self._roles(False,False)

    def freeze(self, backup_directory):
        plan = self.plan
        cutover._private_directory(self.receipts)
        backup = cutover._selected_rehearsal_path(backup_directory,plan.shared_mount)
        cutover._private_directory(backup)
        if any(self.receipts.iterdir()) or any(backup.iterdir()) or candidate._overlap(self.receipts,backup):
            raise RuntimeError("fresh separate frozen operator artifacts required")
        # Reject unsupported extents before interrupting any role.
        origin = cutover._frozen_source(plan).lstat()
        if (origin.st_size<=0 or origin.st_size>64*1024*1024):
            raise RuntimeError("legacy database extent is outside selected native stage contract")
        _,voice = self._roles(True,True)
        _voice_runtime_mount(voice)
        self.idle()
        if self.maintenance("status").get("draining") is not False:
            raise RuntimeError("legacy voice already has a maintenance owner")
        cutover._write_private_receipt(self.receipts,"freeze-intent.json",{
            "status":"legacy_freeze_intent","revision":plan.revision,
            "backend_id":plan.backend_id,"voice_id":plan.voice_id,
        })
        try:
            self.maintenance("drain")
            deadline = time.monotonic()+90
            while True:
                status = self.maintenance("status")
                if status.get("draining") is not True:
                    raise RuntimeError("legacy voice drain ownership lost")
                if status.get("safe") is True and all(type(status.get(k)) is int and status[k]==0 for k in ("admissions","audio","prepared")):
                    break
                if time.monotonic()>=deadline:
                    raise RuntimeError("legacy voice drain did not complete")
                time.sleep(.25)
            self._roles(True,True)
            self.idle()
            self.run(["docker","stop","--time","40",plan.voice_id],timeout=60)
            self._roles(True,False)
            self.run(["docker","stop","--time","40",plan.backend_id],timeout=60)
            self.verify_exclusive()
            self.frozen = cutover.snapshot_frozen_legacy_source(plan,backup,self.verify_exclusive)
            cutover._write_private_receipt(self.receipts,"frozen-source.json",{
                "status":"legacy_roles_stopped","revision":plan.revision,"backend_id":plan.backend_id,
                "voice_id":plan.voice_id,"backup_sha256":self.frozen.backup.digest,
                "backup_bytes":self.frozen.backup.size,"separate_device":self.frozen.separate_device,
                "production_ready":False,
            })
            return self.frozen
        except Exception:
            # Unknown stop/copy outcomes: no inferred restart. If both roles
            # are still exactly running, reopen only our own maintenance gate.
            try:
                self._roles(True,True)
            except RuntimeError:
                raise RuntimeError("legacy freeze outcome requires exact reconciliation; preserve artifacts") from None
            self.maintenance("open")
            raise

    def mark_candidate_start_attempt(self, container_id):
        # The next actual publisher calls this before its one start attempt.
        # An independent device is necessary but not a claim of full recovery.
        if (not self.frozen or not self.frozen.separate_device or self.candidate_attempted
                or not cutover.HEX64.fullmatch(container_id)):
            raise RuntimeError("independent frozen source or exact candidate required")
        cutover.verify_frozen_legacy_source(self.plan,self.frozen,self.verify_exclusive)
        cutover._write_private_receipt(self.receipts,"candidate-start-intent.json",{
            "status":"candidate_start_attempt","container_id":container_id,
            "source_backup_sha256":self.frozen.backup.digest,"revision":self.plan.revision,
        })
        self.candidate_attempted = True

    def rollback_before_candidate(self, snapshot):
        if (snapshot != self.frozen or self.candidate_attempted
                or os.path.lexists(self.receipts/"candidate-start-intent.json")):
            raise RuntimeError("candidate outcome may be unknown; preserve both databases")
        cutover.verify_frozen_legacy_source(self.plan,snapshot,self.verify_exclusive)
        cutover._write_private_receipt(self.receipts,"legacy-restart-intent.json",{
            "status":"legacy_restart_intent","revision":self.plan.revision,
            "source_backup_sha256":snapshot.backup.digest,
        })
        self.run(["docker","start",self.plan.backend_id],timeout=60)
        self._roles(True,False)
        self.run(["docker","start",self.plan.voice_id],timeout=60)
        self._roles(True,True)
        self.health()
        if self.maintenance("open").get("draining") is not False:
            raise RuntimeError("legacy maintenance reopening outcome unavailable")
        cutover._write_private_receipt(self.receipts,"legacy-restarted.json",{
            "status":"legacy_restarted","revision":self.plan.revision,
            "backend_id":self.plan.backend_id,"voice_id":self.plan.voice_id,
            "source_backup_sha256":snapshot.backup.digest,
        })


def _full_runtime_http(port):
    # No redirect/proxy/fallback; compare actual selected loopback response.
    for path, expected in (("/healthz",{"status":"ok","service":"userio-native-server"}),
                           ("/readyz",{"status":"ready","service":"userio-native-server"})):
        connection = http.client.HTTPConnection("127.0.0.1",port,timeout=3)
        try:
            connection.request("GET",path,headers={"Accept":"application/json","Connection":"close"})
            response = connection.getresponse()
            body = response.read(8193)
            if (response.status!=200 or len(body)>8192 or json.loads(body)!=expected
                    or response.getheader("Cache-Control")!="no-store"):
                raise RuntimeError("full native runtime readiness unavailable")
        except (OSError,ValueError,http.client.HTTPException) as error:
            raise RuntimeError("full native runtime readiness unavailable") from error
        finally:
            connection.close()


def verify_promotion_preflight(plan, stage_receipt_directory, *, repo, git_argv):
    """Exact actual candidate evidence and readiness before any legacy stop.

    The current stage-only publisher deliberately emits production_ready=false
    and its native listener returns 503. It cannot pass this preflight.
    """
    publish = cutover._selected_rehearsal_path(stage_receipt_directory,plan.shared_mount)
    cutover._private_directory(publish)
    report = cutover._private_small_json(publish/"candidate-receipt.json")
    if (not isinstance(report,dict) or report.get("status")!="stage_candidate_running"
            or report.get("revision")!=plan.revision or report.get("production_ready") is not True):
        raise RuntimeError("full native candidate acceptance unavailable")
    container = report.get("container_id")
    image = report.get("image_id")
    port = report.get("loopback_port")
    if (not isinstance(container,str) or not cutover.HEX64.fullmatch(container)
            or not isinstance(image,str) or not image.startswith("sha256:") or not cutover.HEX64.fullmatch(image[7:])
            or type(port) is not int or not 1<=port<=65535
            or not all(isinstance(report.get(k),str) and cutover.HEX64.fullmatch(report[k])
                       for k in ("binary_sha256","source_backup_sha256","activation_intent_sha256","activated_receipt_sha256"))):
        raise RuntimeError("full native candidate receipt identity unavailable")
    rows = candidate._inspect(container)
    if len(rows)!=1:
        raise RuntimeError("full native candidate inventory unavailable")
    row = rows[0]
    binds = [m for m in row.get("Mounts",[]) if m.get("Type")=="bind"]
    directories = []
    for destination in ("/stage-input","/stage-db","/stage-evidence"):
        matches = [m for m in binds if m.get("Destination")==destination]
        if len(matches)!=1:
            raise RuntimeError("full native candidate mount identity unavailable")
        directories.append(cutover._selected_rehearsal_path(matches[0]["Source"],plan.shared_mount))
    command = (row.get("Config") or {}).get("Cmd")
    if (not isinstance(command,list) or len(command)!=8
            or command[:1]!=["--serve-staged-writer"] or command[2:]!=[
                report["source_backup_sha256"],"/stage-db","/stage-evidence",report["activation_intent_sha256"],"--port","0"]
            or not isinstance(command[1],str) or not command[1].startswith("/stage-input/")
            or Path(command[1]).parent!=Path("/stage-input")):
        raise RuntimeError("full native candidate command identity unavailable")
    candidate._verify_candidate_container(row,container,image,command,directories)
    activated, digest = cutover._private_small_json(directories[2]/"activated-stage-receipt.json",
        owner=candidate.OWNER,with_digest=True)
    if (digest!=report["activated_receipt_sha256"] or not isinstance(activated,dict)
            or activated.get("status")!="staged_writer_activated" or activated.get("production_ready") is not True
            or any(activated.get(field)!=report[field] for field in ("revision","binary_sha256","source_backup_sha256","activation_intent_sha256"))
            or activated.get("backend_id")!=plan.backend_id or activated.get("voice_id")!=plan.voice_id):
        raise RuntimeError("full native activated stage acceptance unavailable")
    candidate._current_roles(plan)
    candidate._verify_image(image,plan.revision,report["binary_sha256"],repo,git_argv)
    if candidate._candidate_port(container)!=port:
        raise RuntimeError("full native candidate listener changed")
    _full_runtime_http(port)
    candidate._current_roles(plan)
    candidate._verify_candidate_container(candidate._inspect(container)[0],container,image,command,directories)
    # This never authorizes switching the old copy. The actual freeze must
    # obtain a fresh source after both legacy roles stop.
    return {"status":"native_promotion_preflight_observed","revision":plan.revision,
            "candidate_id":container,"runtime_activation":"unavailable","fresh_frozen_source_required":True}
