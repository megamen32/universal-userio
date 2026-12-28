"""Exercise the guard's actual remote shell with synthetic host command outputs."""
import importlib.util
import os
from pathlib import Path
import subprocess

import pytest


@pytest.mark.parametrize('scenario,allowed', [
    ('unrelated', True), ('asterisk', False), ('listener', False),
    ('inspect_failed', False), ('inventory_changed', False), ('top_empty', False),
    ('ps_failed', False), ('namespace_failed', False), ('host_ps_failed', False),
    ('top_header', False), ('ss_empty', False), ('ss_malformed', False),
    ('second_netns', False), ('namespace_changed', False),
    ('bad_port', False), ('start_changed', False), ('membership_changed', False),
    ('membership_wrong', False), ('valid_listeners', True),
    ('membership_suffix', False), ('membership_prefix', False), ('systemd_cgroup', True), ('descendant_cgroup', True),
    ('transient_add', True), ('transient_remove', True), ('transient_sip', False),
    ('transient_asterisk', False), ('permanent_churn', False), ('generation_changed', False),
    ('multiword_command', True), ('missing_command', False), ('duplicate_pid', False), ('vanished_process', True), ('vanished_probe', True), ('vanished_cgroup', True), ('one_probe_per_namespace', True),
    ('resample_start_changed', False), ('resample_membership_changed', False),
    ('ns_protected', False), ('ns_malformed', False), ('ns_failed', False),
    ('ipv6_zone', True),
    ('ipv6_zone_inside', True), ('unbalanced_bracket', False), ('empty_zone', False), ('invalid_zone', False),
    ('missing_open', False), ('zone_garbage', False), ('optimized_protected', False),
    ('review_missing_close', False), ('review_empty_scope', False),
])
def test_real_guard_remote_shell(tmp_path, monkeypatch, scenario, allowed):
    path = Path(__file__).resolve().parents[1] / 'scripts/container_release.py'
    spec = importlib.util.spec_from_file_location('release_guard_synthetic', path)
    guard = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(guard)
    fake = tmp_path / 'bin'
    fake.mkdir()
    scripts = {
        'hostname': 'echo test-host',
        'systemctl': 'echo inactive',
        'ps': '[ "$SCENARIO" != host_ps_failed ] || exit 1; echo systemd; echo postgres',
        'sudo': 'shift; if { [ "$SCENARIO" = vanished_process ] || [ "$SCENARIO" = vanished_probe ] || [ "$SCENARIO" = vanished_cgroup ]; } && [ "$1" = test ] && [ "$3" = /proc/124/stat ]; then exit 1; fi; if [ "$1" = test ] && [ "$3" = /proc/123/stat ]; then exit 0; fi; exec "$@"',
        'ss': '''[ "$SCENARIO" != ss_empty ] || exit 0
          if [ "$SCENARIO" = ss_malformed ]; then echo garbage; exit 0; fi
          echo 'Netid State Recv-Q Send-Q Local Address:Port Peer Address:Port'
          if [ "$SCENARIO" = ns_malformed ] && [ "${IN_CONTAINER:-}" = yes ]; then echo bad; fi
          if [ "$SCENARIO" = ns_protected ] && [ "${IN_CONTAINER:-}" = yes ]; then echo 'tcp LISTEN 0 10 0.0.0.0:5060 0.0.0.0:*'; fi
          if [ "$SCENARIO" = bad_port ]; then echo 'tcp LISTEN 0 10 0.0.0.0:5060x 0.0.0.0:*'; fi
          if [ "$SCENARIO" = valid_listeners ]; then echo 'udp UNCONN 0 0 127.0.0.53%lo:53 0.0.0.0:*'; echo 'tcp LISTEN 0 10 [::1]:443 [::]:*'; fi
          if [ "$SCENARIO" = ipv6_zone ]; then echo 'udp UNCONN 0 0 [fe80::1]%eth0:546 [::]:*'; fi
          if [ "$SCENARIO" = ipv6_zone_inside ]; then echo 'udp UNCONN 0 0 [fe80::1%eth0]:546 [::]:*'; fi
          if [ "$SCENARIO" = unbalanced_bracket ]; then echo 'udp UNCONN 0 0 [fe80::1%eth0:546 [::]:*'; fi
          if [ "$SCENARIO" = empty_zone ]; then echo 'udp UNCONN 0 0 [fe80::1]%:546 [::]:*'; fi
          if [ "$SCENARIO" = invalid_zone ]; then echo 'udp UNCONN 0 0 [fe80::1]%bad!zone:546 [::]:*'; fi
          if [ "$SCENARIO" = missing_open ]; then echo 'tcp LISTEN 0 10 ::1]:443 [::]:*'; fi
          if [ "$SCENARIO" = zone_garbage ]; then echo 'tcp LISTEN 0 10 [::1]%eth0]garbage:443 [::]:*'; fi
          if [ "$SCENARIO" = review_missing_close ]; then echo 'tcp LISTEN 0 10 [::1:443 [::]:*'; fi
          if [ "$SCENARIO" = review_empty_scope ]; then echo 'tcp LISTEN 0 10 [::1]%:443 [::]:*'; fi
          if [ "$SCENARIO" = optimized_protected ] && [ "${IN_CONTAINER:-}" = yes ]; then echo 'tcp LISTEN 0 10 0.0.0.0:5060 0.0.0.0:*'; fi
          if [ "$SCENARIO" = listener ] && [ "${IN_CONTAINER:-}" = yes ]; then echo "tcp LISTEN 0 10 0.0.0.0:5060 0.0.0.0:*"; fi
          if { [ "$SCENARIO" = second_netns ] || [ "$SCENARIO" = transient_sip ]; } && [ "${TARGET:-}" = 124 ]; then echo "tcp LISTEN 0 10 0.0.0.0:5061 0.0.0.0:*"; fi''',
        'nsenter': '[ "$SCENARIO" != namespace_failed ] && [ "$SCENARIO" != ns_failed ] || exit 1; shift; TARGET=$1; [ "$SCENARIO:$TARGET" != vanished_probe:124 ] || exit 1; [ "$SCENARIO:$TARGET" != one_probe_per_namespace:124 ] || exit 1; export TARGET; shift; shift; IN_CONTAINER=yes; export IN_CONTAINER; exec "$@"',
        'readlink': '''if { [ "$SCENARIO" = second_netns ] || [ "$SCENARIO" = transient_sip ] || [ "$SCENARIO" = vanished_probe ]; } && [ "$1" = /proc/124/ns/net ]; then echo 'net:[124]'; elif [ "$SCENARIO" = namespace_changed ] && [ -e "$STATE.ns" ]; then echo 'net:[999]'; else echo 'net:[123]'; fi; touch "$STATE.ns"''',
        'cat': '''case "$1" in
          */stat) if [ "$SCENARIO" = vanished_process ] && [ "$1" = /proc/124/stat ]; then exit 1; fi; if { [ "$SCENARIO" = start_changed ] && [ -e "$STATE.stat" ]; } || { [ "$SCENARIO" = resample_start_changed ] && [ -e "$STATE.top" ] && [ "$(/bin/cat "$STATE.top")" -ge 2 ]; }; then echo '123 (postgres) S 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 777 0'; else echo '123 (postgres) S 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 555 0'; fi; touch "$STATE.stat";;
          */cgroup) if [ "$SCENARIO" = vanished_cgroup ] && [ "$1" = /proc/124/cgroup ]; then exit 1; fi; id=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; if [ "$SCENARIO" = membership_wrong ] || { [ "$SCENARIO" = membership_changed ] && [ -e "$STATE.cg" ]; }; then echo '0::/docker/not-ours'; elif [ "$SCENARIO" = resample_membership_changed ] && [ -e "$STATE.top" ] && [ "$(/bin/cat "$STATE.top")" -ge 2 ]; then echo "0::/docker/$id/child"; elif [ "$SCENARIO" = membership_suffix ]; then echo "0::/docker/$id-not-the-container"; elif [ "$SCENARIO" = membership_prefix ]; then echo "0::/docker/fake-$id"; elif [ "$SCENARIO" = systemd_cgroup ]; then echo "0::/system.slice/docker-$id.scope"; elif [ "$SCENARIO" = descendant_cgroup ]; then echo "0::/docker/$id/child"; else echo "0::/docker/$id"; fi; touch "$STATE.cg";;
          *) /bin/cat "$@";; esac''',
        'docker': '''case "$1 $2" in
          'ps -q') [ "$SCENARIO" != ps_failed ] || exit 1; if [ "$SCENARIO" = inventory_changed ] && [ -e "$STATE" ]; then echo changed; else echo abc; fi; touch "$STATE";;
          'inspect --format') [ "$SCENARIO" != inspect_failed ] || exit 1; if [ "$3" = '{{.Id}}' ]; then echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; elif [ "$SCENARIO" = generation_changed ] && [ -e "$STATE.gen" ]; then echo 456; else echo 123; touch "$STATE.gen"; fi;;
          'top abc') [ "$SCENARIO" != top_empty ] || exit 0; echo 'PID COMMAND'; [ "$SCENARIO" != top_header ] || exit 0; if [ "$SCENARIO" = asterisk ]; then echo '123 asterisk'; elif [ "$SCENARIO" = multiword_command ]; then echo '123 next-server (v'; elif [ "$SCENARIO" = missing_command ]; then echo '123'; else echo '123 postgres'; fi; [ "$SCENARIO" != duplicate_pid ] || echo '123 helper'; count=0; [ ! -e "$STATE.top" ] || count=$(cat "$STATE.top"); count=$((count+1)); printf %s "$count" > "$STATE.top"; if [ "$SCENARIO" = second_netns ] || [ "$SCENARIO" = one_probe_per_namespace ] || { { [ "$SCENARIO" = vanished_process ] || [ "$SCENARIO" = vanished_probe ] || [ "$SCENARIO" = vanished_cgroup ]; } && [ "$count" -eq 1 ]; } || { [ "$SCENARIO" = transient_add ] && [ "$count" -ge 2 ]; } || { [ "$SCENARIO" = resample_start_changed ] && [ "$count" -ge 2 ]; } || { [ "$SCENARIO" = resample_membership_changed ] && [ "$count" -ge 2 ]; } || { [ "$SCENARIO" = transient_remove ] && [ "$count" -eq 1 ]; } || { [ "$SCENARIO" = transient_sip ] && [ "$count" -ge 2 ]; } || { [ "$SCENARIO" = permanent_churn ] && [ $((count % 2)) -eq 0 ]; }; then echo '124 helper'; fi; if [ "$SCENARIO" = transient_asterisk ] && [ "$count" -ge 2 ]; then echo '124 asterisk'; fi;;
          *) exit 1;; esac''',
    }
    for name, body in scripts.items():
        script = fake / name
        script.write_text('#!/bin/sh\n' + body + '\n')
        script.chmod(0o755)
    env = dict(os.environ, PATH=str(fake) + ':/usr/bin:/bin', SCENARIO=scenario, STATE=str(tmp_path / 'state'))
    if scenario == 'optimized_protected':
        env['PYTHONOPTIMIZE'] = '1'
    monkeypatch.setattr(guard, 'ASTERISK_HOSTS', [('host', 'test-host')])
    def run(args):
        result = subprocess.run(['sh', '-c', args[-1]], env=env, text=True, capture_output=True)
        if result.returncode:
            raise subprocess.CalledProcessError(result.returncode, args, output=result.stdout, stderr=result.stderr)
        return result.stdout.strip()
    monkeypatch.setattr(guard, 'output', run)
    monkeypatch.setattr(guard, 'command', lambda *a, **kw: None)
    monkeypatch.setattr(guard, 'Path', lambda p: tmp_path if p == '/var/lib/universal-userio' else Path(p))
    if allowed:
        guard.assert_idle()
    else:
        expected = {'inventory_changed': 'container_inventory', 'ss_malformed': 'host_listeners',
                    'permanent_churn': 'container_processes', 'membership_wrong': 'process_identity',
                    'second_netns': 'namespace_protected_listener', 'generation_changed': 'container_identity',
                    'ns_protected': 'namespace_protected_listener', 'ns_malformed': 'namespace_malformed_ss',
                    'ns_failed': 'namespace_probe_failed'}.get(scenario, '')
        with pytest.raises(RuntimeError, match='idle guard refused: ' + expected):
            guard.assert_idle()


def test_docker_conflict_category_is_bounded():
    path = Path(__file__).resolve().parents[1] / 'scripts/container_release.py'
    spec = importlib.util.spec_from_file_location('release_conflict_test', path)
    guard = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(guard)
    classify = guard._docker_error_category
    assert classify('DELETE', 'containers/userio-backend', 409, b'{"message":"You cannot remove a running container: private data"}') == 'container_running'
    assert classify('DELETE', 'containers/userio-backend', 409, b'{"message":"removal of container is already in progress"}') == 'removal_in_progress'
    assert classify('DELETE', 'containers/userio-backend', 409, b'{"message":"private secret"}') == 'conflict_unspecified'
    assert classify('GET', 'containers/userio-backend', 409, b'{}') == ''
