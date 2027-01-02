"""Exercise the portable branch of the existing release controller without providers."""
import importlib.util
from pathlib import Path
import pytest


_MODULE={}


def load():
    """The release module of this repository, loaded once for the whole file."""
    if 'module' not in _MODULE:
        path=Path(__file__).resolve().parents[1]/'scripts/voice_container.py'
        spec=importlib.util.spec_from_file_location('portable_voice',path)
        module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
        _MODULE['module']=module
    return _MODULE['module']


IMAGE='ghcr.io/megamen32/universal-userio-voice@sha256:'+'a'*64


def test_portable_standby_has_no_host_code_or_provider_worker():
    module=load();spec=module.create_spec(IMAGE,'standby','/etc/userio-voice','/var/lib/userio-voice',19095)
    assert spec['HostConfig']['Binds']==['/etc/userio-voice:/etc/userio-voice:ro','/var/lib/userio-voice:/var/lib/agentcall']
    assert spec['Cmd']==['serve']
    assert spec['HostConfig']['NetworkMode']=='host'
    assert not any('9092' in value for value in spec['Env'])
    for image,role,port in [('voice:latest','standby',19095),(IMAGE,'standby',9092),(IMAGE,'calls-primary',19095)]:
        with pytest.raises(ValueError):module.create_spec(image,role,'/etc/userio-voice','/var/lib/userio-voice',port)


def test_failed_readiness_restores_previous_without_data_restore(monkeypatch):
    module=load();calls=[]
    old={'Config':{'Labels':{module.LABEL:'1'}},'State':{'Running':True}}
    def api(method,path,body=None,**kwargs):
        calls.append((method,path,body))
        if path.startswith('/images/'):return {'Config':{'Labels':{module.LABEL:'1'}}}
        if method=='GET' and path.endswith('/json'):
            if '-previous' in path:return None
            if len([row for row in calls if row[1]==path])==1:return old
            return {'State':{'Running':False}}
        return {}
    monkeypatch.setattr(module,'api',api)
    with pytest.raises(RuntimeError,match='readiness'):
        module.install(IMAGE,'standby','userio-voice-check','/etc/config','/var/lib/data',19095)
    assert ('POST','/containers/userio-voice-check-previous/rename?name=userio-voice-check',None) in calls
    assert calls[-1]==('POST','/containers/userio-voice-check/start',None)
    assert not any('volume' in path for _,path,_ in calls)


def test_native_primary_is_not_replaced_without_handoff(monkeypatch):
    module=load();calls=[]
    def api(method,path,*args,**kwargs):
        calls.append((method,path))
        if path.startswith('/images/'):return {'Config':{'Labels':{module.LABEL:'1'}}}
        return {'Config':{'Labels':{}},'State':{'Running':True}}
    monkeypatch.setattr(module,'api',api)
    with pytest.raises(RuntimeError,match='native idle handoff'):
        module.install(IMAGE,'calls-primary','userio-voice','/etc/config','/var/lib/data',9092)
    assert all(method=='GET' for method,_ in calls)


def test_image_wires_fixed_matrix_and_fastagent_interpreters():
    root=Path(__file__).resolve().parents[1]
    portable=(root/'Dockerfile').read_text().split('AS portable-voice',1)[1]
    # The canonical gateway spawns these exact paths; a clean host cannot provide them.
    assert 'ln -s /usr/local /opt/universal-userio/.venv' in portable
    assert '/opt/universal-userio/.venv/bin/python -c' in portable
    module=load()
    assert module.runtime_environment({})['AGENTCALL_FAST_AGENT_PYTHON']=='/usr/local/bin/python'
    assert module.runtime_environment({})['AGENTCALL_FAST_AGENT_BIN']=='/usr/local/bin/fast-agent'


def test_portable_image_supplies_the_telegram_worker_interpreter():
    root = Path(__file__).resolve().parents[1]
    requirements = root / 'deploy/containers/requirements-portable-voice.txt'
    assert 'ntgcalls==3.0.6' in requirements.read_text().splitlines()

    portable = (root / 'Dockerfile').read_text().split('AS portable-voice', 1)[1]
    worker_home = '/opt/universal-userio/telegram-call-runtime'
    assert f'ln -s /usr/local {worker_home}' in portable
    assert (f"{worker_home}/bin/python -c "
            "'from ntgcalls import NTgCalls; import universal_userio.telegram_call_worker'") in portable


def test_same_healthy_digest_is_a_noop_for_primary(monkeypatch,tmp_path):
    module=load();calls=[]
    _isolate_host_paths(monkeypatch, tmp_path)
    image_id='sha256:'+'c'*64
    def api(method,path,*args,**kwargs):
        calls.append((method,path))
        if path.startswith('/images/'):
            return {'Id':image_id,'Config':{'Labels':{module.LABEL:'1'}}}
        return {'Id':'existing','Image':image_id,
                'Config':{'Labels':{module.LABEL:'1','com.userio.role':'calls-primary'},
                          'Env':['USERIO_VOICE_ROLE=calls-primary','USERIO_VOICE_PORT=9092']},
                'HostConfig':{'Binds':['/etc/config:/etc/userio-voice:ro','/var/lib/data:/var/lib/agentcall',
                                       '/run/agentcall:/run/agentcall','/run/asterisk:/run/asterisk:ro']},
                'State':{'Running':True,'Health':{'Status':'healthy'}}}
    monkeypatch.setattr(module,'api',api)
    assert module.install(IMAGE,'calls-primary','userio-voice','/etc/config','/var/lib/data',9092)['status']=='unchanged'
    assert all(method=='GET' for method,_ in calls)


def test_portable_dependencies_use_constrained_voice_import_closure():
    root=Path(__file__).resolve().parents[1]
    text=(root/'deploy/containers/requirements-portable-voice.txt').read_text()
    assert '-c requirements.txt' in text
    for value in ('livekit==1.1.20','aiohttp==3.14.4','websockets==15.0.1','pydantic==2.13.5','fast-agent-mcp==0.10.43','numpy==2.5.4'):
        assert value in text
    portable=(root/'Dockerfile').read_text().split('AS portable-voice',1)[1]
    assert '-r /tmp/requirements-portable-voice.txt' in portable
    assert '-r /tmp/userio-requirements.txt' not in portable


def test_graceful_docker_stop_fits_inside_the_client_deadline():
    module=load()
    spec=module.create_spec(IMAGE,'standby','/etc/config','/var/lib/data',19095)
    assert spec['HostConfig'].get('Init') is True, 'gateway must receive SIGTERM through Docker init'
    assert module.DOCKER_TIMEOUT >= module.STOP_TIMEOUT + 10


def test_stopped_component_is_replaced_without_repeating_stop(monkeypatch):
    module=load();calls=[];reads=0
    def api(method,path,body=None,**kwargs):
        nonlocal reads
        calls.append((method,path))
        if path.startswith('/images/'):return {'Config':{'Labels':{module.LABEL:'1'}}}
        if method=='GET' and path.endswith('/json'):
            if '-previous' in path:return None
            reads+=1
            if reads==1:return {'Config':{'Labels':{module.LABEL:'1'}},'State':{'Running':False}}
            return {'Id':'candidate','State':{'Running':True,'Health':{'Status':'healthy'}}}
        if '/stop?' in path:raise RuntimeError('Docker POST failed HTTP 304')
        return {}
    monkeypatch.setattr(module,'api',api)
    assert module.install(IMAGE,'standby','userio-voice-check','/etc/config','/var/lib/data',19095)['status']=='installed'
    assert not any('/stop?' in path for _,path in calls)


def test_older_rollback_is_preserved_after_health(monkeypatch):
    module=load();calls=[];reads=0
    def api(method,path,body=None,**kwargs):
        nonlocal reads
        calls.append((method,path))
        if path.startswith('/images/'):return {'Config':{'Labels':{module.LABEL:'1'}}}
        if method=='GET' and path.endswith('/json'):
            if '-previous-older' in path:return None
            if '-previous/' in path:return {'Id':'older0123456789','Config':{'Labels':{module.LABEL:'1'}},'State':{'Running':False}}
            reads+=1
            if reads==1:return {'Config':{'Labels':{module.LABEL:'1'}},'State':{'Running':False}}
            return {'Id':'candidate','State':{'Running':True,'Health':{'Status':'healthy'}}}
        return {}
    monkeypatch.setattr(module,'api',api)
    result=module.install(IMAGE,'standby','userio-voice-check','/etc/config','/var/lib/data',19095)
    assert result['status']=='installed'
    assert result['preserved_rollback']=='userio-voice-check-previous-older0123456'
    assert not any(method=='DELETE' for method,_ in calls)


def test_primary_exports_existing_typed_gateway_ipc_but_standby_does_not():
    module=load()
    primary=module.create_spec(IMAGE,'calls-primary','/etc/config','/var/lib/data',9092)
    assert '/run/agentcall:/run/agentcall' in primary['HostConfig']['Binds']
    assert '/run/agentcall' not in primary['HostConfig']['Tmpfs']
    standby=module.create_spec(IMAGE,'standby','/etc/config','/var/lib/data',19095)
    assert '/run/agentcall:/run/agentcall' not in standby['HostConfig']['Binds']


def test_portable_gsm_primary_has_native_cli_and_standby_has_no_pbx_access():
    module = load()
    primary = module.create_spec(IMAGE, 'calls-primary', '/etc/config', '/var/lib/data', 9092)
    standby = module.create_spec(IMAGE, 'standby', '/etc/config', '/var/lib/data', 19095)
    pbx = '/run/asterisk:/run/asterisk:ro'
    assert pbx in primary['HostConfig']['Binds']
    assert pbx not in standby['HostConfig']['Binds']
    dockerfile = (Path(__file__).resolve().parents[1] / 'Dockerfile').read_text()
    portable = dockerfile.split('AS portable-voice\n', 1)[1].split('\nFROM ', 1)[0]
    assert 'COPY --from=asterisk-client /out/ /opt/userio-migration-deps/' in portable
    assert '/usr/sbin/asterisk' in portable


def test_incoming_health_checks_actual_host_gid_and_mode():
    from types import SimpleNamespace
    module=load()
    class Path:
        gid=147;mode=0o140660
        def stat(self):return SimpleNamespace(st_gid=self.gid,st_mode=self.mode)
    path=Path();settings={'AGENTCALL_INCOMING_SOCKET_GID':'147'}
    assert module.incoming_socket_ready(path,settings)
    path.gid=163;assert not module.incoming_socket_ready(path,settings)
    path.gid=147;path.mode=0o140666;assert not module.incoming_socket_ready(path,settings)
    assert not module.incoming_socket_ready(path,{'AGENTCALL_INCOMING_SOCKET_GID':'147 '})


def _isolate_host_paths(monkeypatch, tmp_path):
    """Keep the host paths of this machine out of the component specification."""
    module = load()
    absent = tmp_path / 'absent'
    for name in ('SECRETARY_STATE', 'FAST_AGENT_HOME', 'FAST_AGENT_STATE',
                 'FAST_AGENT_TOOL', 'FAST_AGENT_PYTHON_HOME', 'NOTICEPLACE_HOME',
                 'NOTICEPLACE_MESH', 'NOTICEPLACE_MCP_ENV'):
        monkeypatch.setattr(module, name, str(absent))
    return absent


def test_primary_reads_the_supervised_secretary_credential_and_standby_never(monkeypatch,tmp_path):
    """The app credential rotates; a private copy of it dies with the rotation."""
    module=load()
    state=tmp_path/'agentcall-secretary'
    state.mkdir()
    monkeypatch.setattr(module,'SECRETARY_STATE',str(state))
    primary=module.create_spec(IMAGE,'calls-primary','/etc/config','/var/lib/data',9092)
    assert f'{state}:{state}:ro' in primary['HostConfig']['Binds']
    standby=module.create_spec(IMAGE,'standby','/etc/config','/var/lib/data',19095)
    assert f'{state}:{state}:ro' not in standby['HostConfig']['Binds']


def test_primary_keeps_its_binds_when_no_supervised_state_exists(monkeypatch,tmp_path):
    """A host without the supervised transport keeps exactly the previous binds."""
    module=load()
    missing=tmp_path/'absent'
    _isolate_host_paths(monkeypatch, tmp_path)
    primary=module.create_spec(IMAGE,'calls-primary','/etc/config','/var/lib/data',9092)
    assert primary['HostConfig']['Binds']==['/etc/config:/etc/userio-voice:ro',
                                          '/var/lib/data:/var/lib/agentcall',
                                          '/run/agentcall:/run/agentcall','/run/asterisk:/run/asterisk:ro']


def test_primary_mounts_the_fast_agent_home_of_the_incident_brain(monkeypatch,tmp_path):
    """The incidents mode needs the deployed fast agent home of this host."""
    module=load()
    home=tmp_path/'fast-agent-home'
    home.mkdir()
    (home/'fastagent.config.yaml').write_text('model: voice\n')
    state=tmp_path/'noticeplace-phone'
    state.mkdir()
    monkeypatch.setattr(module,'FAST_AGENT_HOME',str(home))
    monkeypatch.setattr(module,'FAST_AGENT_STATE',str(state))
    monkeypatch.setattr(module,'FAST_AGENT_TOOL',str(tmp_path/'absent-tool'))
    monkeypatch.setattr(module,'FAST_AGENT_PYTHON_HOME',str(tmp_path/'absent-python'))
    monkeypatch.setattr(module,'SECRETARY_STATE',str(tmp_path/'absent'))
    primary=module.create_spec(IMAGE,'calls-primary','/etc/config','/var/lib/data',9092)
    assert f'{home}:{home}:ro' in primary['HostConfig']['Binds']
    assert f'{state}:{state}:rw' in primary['HostConfig']['Binds']


def test_primary_keeps_its_binds_without_a_fast_agent_home(monkeypatch,tmp_path):
    """A host without the fast agent home keeps exactly the previous binds."""
    module=load()
    _isolate_host_paths(monkeypatch, tmp_path)
    primary=module.create_spec(IMAGE,'calls-primary','/etc/config','/var/lib/data',9092)
    assert primary['HostConfig']['Binds']==['/etc/config:/etc/userio-voice:ro',
                                          '/var/lib/data:/var/lib/agentcall',
                                          '/run/agentcall:/run/agentcall','/run/asterisk:/run/asterisk:ro']


def test_primary_mounts_the_fast_agent_tool_and_its_interpreter(monkeypatch,tmp_path):
    """The incident worker is a host tool; the primary needs its environment."""
    module=load()
    tool=tmp_path/'fast-agent-mcp'
    tool.mkdir()
    python_home=tmp_path/'uv-python'
    python_home.mkdir()
    _isolate_host_paths(monkeypatch, tmp_path)
    monkeypatch.setattr(module,'SECRETARY_STATE',str(tmp_path/'absent-secretary'))
    monkeypatch.setattr(module,'FAST_AGENT_TOOL',str(tool))
    monkeypatch.setattr(module,'FAST_AGENT_PYTHON_HOME',str(python_home))
    primary=module.create_spec(IMAGE,'calls-primary','/etc/config','/var/lib/data',9092)
    assert f'{tool}:{tool}:ro' in primary['HostConfig']['Binds']
    assert f'{python_home}:{python_home}:ro' in primary['HostConfig']['Binds']
    standby=module.create_spec(IMAGE,'standby','/etc/config','/var/lib/data',19095)
    assert f'{tool}:{tool}:ro' not in standby['HostConfig']['Binds']


def test_primary_mounts_the_mcp_servers_of_the_incident_brain(monkeypatch,tmp_path):
    """The incident worker starts MCP servers that live on this host."""
    module=load()
    absent=tmp_path/'absent'
    for name in ('FAST_AGENT_HOME','FAST_AGENT_STATE','FAST_AGENT_TOOL',
                 'FAST_AGENT_PYTHON_HOME','SECRETARY_STATE'):
        monkeypatch.setattr(module,name,str(absent))
    home=tmp_path/'noticeplace'
    home.mkdir()
    mesh=tmp_path/'mesh'
    mesh.mkdir()
    env_file=tmp_path/'noticeplace-voice-mcp.env'
    env_file.write_text('TOKEN=<hidden>\n')
    monkeypatch.setattr(module,'NOTICEPLACE_HOME',str(home))
    monkeypatch.setattr(module,'NOTICEPLACE_MESH',str(mesh))
    monkeypatch.setattr(module,'NOTICEPLACE_MCP_ENV',str(env_file))
    primary=module.create_spec(IMAGE,'calls-primary','/etc/config','/var/lib/data',9092)
    assert f'{home}:{home}:ro' in primary['HostConfig']['Binds']
    assert f'{mesh}:{mesh}:rw' in primary['HostConfig']['Binds']
    assert f'{env_file}:{env_file}:ro' in primary['HostConfig']['Binds']


def test_portable_gateway_supervises_and_stops_transcription_worker(monkeypatch,tmp_path):
    module=load(); processes=[]
    class Process:
        def __init__(self, args): self.args=args; self.pid=123; self.returncode=None; processes.append(self)
        def poll(self): return self.returncode
        def wait(self, timeout=None):
            if self.args[-1]=='transcriptions' and self.returncode is None:
                raise module.subprocess.TimeoutExpired(self.args, timeout)
            return self.returncode if self.returncode is not None else 0
        def terminate(self): self.returncode=-15
    monkeypatch.setattr(module.subprocess,'Popen',lambda args: Process(args))
    monkeypatch.setattr(module.signal,'signal',lambda *_:None)
    monkeypatch.setattr(module,'TRANSCRIPTION_PID',tmp_path/'worker.pid')
    assert module.supervise_gateway(['gateway']) == 0
    assert processes[0].args[-1] == 'transcriptions'
    assert processes[1].args == ['gateway']
    assert processes[0].returncode == -15
