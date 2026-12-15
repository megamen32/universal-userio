"""Exercise the packaged bridge and supervisor without a provider or host network."""
import json
import os
from pathlib import Path
import subprocess
import sys
import importlib.util
from types import SimpleNamespace


ROOT = Path(__file__).resolve().parents[1]


def test_failed_bind_reports_unknown_and_clean_start_is_quiet(tmp_path):
    script = r'''
import json, os, socket, subprocess, sys, time
from pathlib import Path
root, temp = map(Path, sys.argv[1:])
subprocess.run(['ip', 'link', 'set', 'lo', 'up'], check=True)
sock = socket.socket(); sock.bind(('127.0.0.1', 0)); sock.listen()
port = sock.getsockname()[1]
core = socket.socket(); core.bind(('127.0.0.1', 0)); core_port=core.getsockname()[1]; core.close()
bridge = root/'deploy/whatsapp-qr-connector'
env = {'PORT': str(port), 'USERIO_WHATSAPP_STATE_DIR': str(temp/'state')}
config = {'primary':'core', 'ready_url':f'http://127.0.0.1:{core_port}/', 'processes':[
 {'name':'core','cwd':str(temp),'command':[sys.executable,'-m','http.server',str(core_port),'--bind','127.0.0.1']},
 {'name':'whatsapp','cwd':str(bridge),'command':['node','--loader',str(bridge/'fixtures/mock-loader.mjs'),str(bridge/'server.mjs')], 'environment':env}]}
(temp/'config.json').write_text(json.dumps(config))
runenv = dict(os.environ, PYTHONPATH=str(root/'src'), PYTHONDONTWRITEBYTECODE='1')
launch = 'from pathlib import Path; from universal_userio.container_runtime import Supervisor,load_config; import sys; Supervisor(load_config(Path(sys.argv[1])),status=Path(sys.argv[2])).run()'
proc = subprocess.Popen([sys.executable,'-c',launch,str(temp/'config.json'),str(temp/'status.json')], env=runenv, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
try:
 import select
 lines=[]; deadline=time.monotonic()+12
 while time.monotonic()<deadline:
  if select.select([proc.stdout],[],[],.25)[0]:
   line=proc.stdout.readline(); lines.append(line)
   if 'userio_whatsapp_bind_failure' in line: break
 assert any('userio_whatsapp_bind_failure' in line for line in lines), 'missing failure diagnostic: '+''.join(lines)[-1000:]
 record=next(json.loads(line) for line in lines if 'userio_whatsapp_bind_failure' in line)
 assert record['port']==port and record['owner']=='unknown' and record['phase']=='bind_failure'
 assert sock.fileno()>=0
finally:
 proc.terminate(); proc.communicate(timeout=15); sock.close()
env = dict(os.environ, **env)
child=subprocess.Popen(['node','--loader',str(bridge/'fixtures/mock-loader.mjs'),str(bridge/'server.mjs')],cwd=bridge,env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
try:
 time.sleep(1); assert child.poll() is None
finally:
 child.terminate(); out,err=child.communicate(timeout=5)
 assert 'userio_whatsapp_bind_failure' not in out+err
'''
    result = subprocess.run(['unshare', '-Urn', sys.executable, '-c', script, str(ROOT), str(tmp_path)],
                            text=True, capture_output=True, timeout=40)
    assert result.returncode == 0, result.stdout + result.stderr


def test_host_observer_unknown_when_socket_owner_not_visible(tmp_path, monkeypatch):
    spec = importlib.util.spec_from_file_location('release_bind_test', ROOT/'scripts/container_release.py')
    release = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(release)
    event = json.dumps({'event':'userio_whatsapp_bind_failure','port':18096,'timestamp':'2026-12-15T14:55:00.000Z'})
    def run(argv, **kwargs):
        if argv[0] == 'docker':
            return SimpleNamespace(stdout=event, stderr='')
        return SimpleNamespace(stdout='LISTEN 0 511 127.0.0.1:18096 0.0.0.0:*', stderr='')
    monkeypatch.setattr(release.subprocess, 'run', run)
    assert release._observe_whatsapp_bind(tmp_path)
    record = json.loads((tmp_path/'whatsapp-bind-observation.json').read_text())
    assert record['phase'] == 'later_host_sample' and record['owner'] == 'unknown'
    assert record['bind_timestamp'] == '2026-12-15T14:55:00.000Z'


def test_observer_failure_never_raises(tmp_path, monkeypatch):
    spec = importlib.util.spec_from_file_location('release_bind_failure_test', ROOT/'scripts/container_release.py')
    release = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(release)
    def fail(*args, **kwargs):
        raise PermissionError('synthetic')
    monkeypatch.setattr(release.subprocess, 'run', fail)
    assert release._observe_whatsapp_bind(tmp_path) is False


def test_existing_observation_is_not_overwritten(tmp_path, monkeypatch):
    spec = importlib.util.spec_from_file_location('release_existing_test', ROOT/'scripts/container_release.py')
    release = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(release)
    artifact = tmp_path/'whatsapp-bind-observation.json'
    artifact.write_text('{"owner":"earlier"}')
    def fail(*args, **kwargs):
        raise AssertionError('must not re-observe')
    monkeypatch.setattr(release.subprocess, 'run', fail)
    assert release._observe_whatsapp_bind(tmp_path, 'candidate')
    assert json.loads(artifact.read_text())['owner'] == 'earlier'


def test_host_observer_finds_disposable_listener(tmp_path):
    script = r'''
import importlib.util, json, os, socket, subprocess, sys
from pathlib import Path
root, temp = map(Path, sys.argv[1:])
subprocess.run(['ip','link','set','lo','up'],check=True)
sock=socket.socket(); sock.bind(('127.0.0.1',18096)); sock.listen()
spec=importlib.util.spec_from_file_location('release',root/'scripts/container_release.py')
module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
real=module.subprocess.run
def run(args,**kwargs):
 if args[0]=='docker':
  class Result: stdout=json.dumps({'event':'userio_whatsapp_bind_failure','port':18096,'timestamp':'2026-12-15T14:55:00.000Z'});stderr=''
  return Result()
 return real(args,**kwargs)
module.subprocess.run=run
assert module._observe_whatsapp_bind(temp)
result=json.loads((temp/'whatsapp-bind-observation.json').read_text())
assert result['owner']['pid']==os.getpid(), result
assert result['phase']=='later_host_sample'
sock.close()
'''
    result = subprocess.run(['unshare','-Urn',sys.executable,'-c',script,str(ROOT),str(tmp_path)],
                            text=True,capture_output=True,timeout=10)
    assert result.returncode == 0, result.stdout + result.stderr
