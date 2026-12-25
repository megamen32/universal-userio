"""Run the existing one-shot QA image on a disposable GitHub-hosted Docker runner.

This module is a test orchestrator only. It never starts a real provider or
retries a call. Build/export happen separately before this module is invoked.
"""
from __future__ import annotations

import argparse
import ipaddress
import json
import os
from pathlib import Path
import re
import subprocess
import uuid


SYNAPSE = 'matrixdotorg/synapse:v1.167.1'
LIVEKIT = 'livekit/livekit-server:v1.9.12'
QA_NAMESPACE = 'userio-qa'
IMAGE = 'userio-matrix-media-qa:local'
ROLES = ('prepare', 'synapse', 'livekit', 'media')
OWNER_LABEL = 'io.userio.matrix-qa.owner'


class Names:
    def __init__(self, prefix):
        if re.fullmatch(r'userio-qa-[a-z0-9-]+', prefix) is None:
            raise ValueError('invalid disposable resource name')
        self.prefix = prefix
        self.anchor = prefix + '-anchor'
        self.network = prefix + '-net'
        self.scratch = prefix + '-scratch'

    def role(self, role):
        if role not in ROLES:
            raise ValueError('unknown fixture role')
        return self.prefix + '-' + role


def image_id(value):
    if not isinstance(value, str) or re.fullmatch(r'sha256:[0-9a-f]{64}', value) is None:
        raise ValueError('invalid image identity')
    return value


def network_argv(names):
    return ['docker', 'network', 'create', '--driver', 'bridge', '--internal',
            '--opt', 'com.docker.network.bridge.gateway_mode_ipv4=isolated',
            '--label', OWNER_LABEL + '=' + names.prefix, names.network]


def volume_argv(names):
    return ['docker', 'volume', 'create', '--driver', 'local', '--opt', 'type=tmpfs',
            '--opt', 'device=tmpfs', '--opt', 'o=size=128m,uid=10001,gid=10001,mode=0700',
            '--label', OWNER_LABEL + '=' + names.prefix, names.scratch]


def sandbox_argv(name, network, owner, *, memory='768m'):
    return ['docker', 'run', '--pull', 'never', '--name', name,
            '--network', network, '--label', OWNER_LABEL + '=' + owner, '--user', '10001:10001', '--cap-drop', 'ALL',
            '--security-opt', 'no-new-privileges', '--read-only', '--log-driver', 'none',
            '--memory', memory, '--cpus', '1', '--pids-limit', '128']


def anchor_argv(names, image):
    return sandbox_argv(names.anchor, names.network, names.prefix, memory='128m') + [
        '--detach', '--dns', '127.0.0.1',
        # Keep the bounded tmpfs volume mounted across the prepare exit.
        '--mount', 'type=volume,source=' + names.scratch + ',target=/qa,volume-nocopy',
        '--entrypoint', 'python', image_id(image), '-c', 'import time; time.sleep(300)']


def container_argv(names, role, image, pod_ip):
    address = ipaddress.IPv4Address(pod_ip)
    if not address.is_private or address.is_loopback or address.is_link_local:
        raise ValueError('isolated private pod address required')
    kind = {
        'prepare': ('python', ['/opt/qa/prepare.py']),
        'synapse': ('/bin/sh', ['-ec', 'python -m synapse.app.homeserver -c /qa/synapse.json --generate-keys && exec python -m synapse.app.homeserver -c /qa/synapse.json']),
        'livekit': ('/livekit-server', ['--config', '/qa/livekit.json']),
        'media': ('python', ['/opt/qa/run.py']),
    }
    entry, args = kind[role]
    command = sandbox_argv(names.role(role), 'container:' + names.anchor, names.prefix)
    if role in ('synapse', 'livekit'):
        command.append('--detach')
    command += ['--env', 'QA_NAMESPACE=' + QA_NAMESPACE, '--env', 'QA_POD_IP=' + str(address),
                '--env', 'HOME=/qa', '--env', 'TMPDIR=/qa',
                '--mount', 'type=volume,source=' + names.scratch + ',target=/qa,volume-nocopy']
    # The official Synapse image declares /data as a volume. Explicitly use
    # the same bounded fixture volume, never an implicit anonymous volume.
    if role == 'synapse':
        command += ['--mount', 'type=volume,source=' + names.scratch + ',target=/data,volume-nocopy']
    return command + ['--entrypoint', entry, image_id(image), *args]


def unique_json(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate receipt key')
        result[key] = value
    return result


def media_receipt(raw):
    if len(raw) > 4096:
        raise ValueError('media receipt exceeds bound')
    data = json.loads(raw, object_pairs_hook=unique_json)
    required = {'result': 'PASS', 'scope': 'isolated Matrix transport only',
                'caller_recognized': 'b', 'recipient_recognized': 'a',
                'completed': True, 'answered': True, 'same_request_id': True,
                'call_membership_cleared': True, 'physical_calls': 0,
                'admission': 'completed', 'start_attempted': True,
                'rtc_power_policy_verified': True, 'unrelated_state_denied': True,
                'exact_pair_verified': True}
    counts = ('caller_received_pcm_bytes', 'recipient_received_pcm_bytes')
    if (not isinstance(data, dict) or set(data) != set(required) | set(counts)
            or any(type(data[key]) is not type(value) or data[key] != value for key, value in required.items())
            or any(type(data[key]) is not int or not 0 < data[key] <= 10 * 1024 * 1024 for key in counts)):
        raise ValueError('media acceptance receipt invalid')
    return data


def run(command, *, timeout=60, check=True):
    # No Docker logs, stderr, generated configuration, or credential values
    # are reflected to the workflow log. Only fixed stage labels are emitted.
    return subprocess.run(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, timeout=timeout, check=check)


def inspect_image(tag):
    data = json.loads(run(['docker', 'image', 'inspect', tag]).stdout)
    if len(data) != 1 or data[0].get('Os') != 'linux' or data[0].get('Architecture') != 'amd64':
        raise ValueError('unexpected fixture image')
    return image_id(data[0]['Id']), set((data[0]['Config'].get('Volumes') or {}).keys())


def verify_network(names):
    result = json.loads(run(['docker', 'network', 'inspect', names.network]).stdout)
    if (len(result) != 1 or result[0].get('Internal') is not True
            or result[0].get('EnableIPv6') is not False
            or result[0].get('Options', {}).get('com.docker.network.bridge.gateway_mode_ipv4') != 'isolated'):
        raise ValueError('internal isolated Docker network required')
    pod = json.loads(run(['docker', 'inspect', names.anchor]).stdout)
    networks = pod[0]['NetworkSettings']['Networks']
    if set(networks) != {names.network} or pod[0]['HostConfig'].get('PortBindings'):
        raise ValueError('unexpected fixture network attachment')
    address = str(ipaddress.IPv4Address(networks[names.network]['IPAddress']))
    # Verify namespace routing, not just Docker's declarative network policy.
    # IPv6 may report unreachable default routes on loopback; no external
    # interface may have a default route. Never probe a public endpoint.
    script = (
        "from pathlib import Path\n"
        "v4=Path('/proc/net/route').read_text().splitlines()[1:]\n"
        "v6=Path('/proc/net/ipv6_route').read_text().splitlines()\n"
        "assert not any(x.split()[1]=='00000000' and x.split()[0]!='lo' for x in v4)\n"
        "assert not any(x.split()[0]=='0'*32 and x.split()[1]=='00' and x.split()[-1]!='lo' for x in v6)\n")
    run(['docker', 'exec', names.anchor, 'python', '-c', script])
    return address


def read_admission(names):
    from qa_diagnostic import admission_fields, decode_marker
    # The anchor already owns the QA-only scratch mount. Read only the
    # fixed, bounded sanitized marker, never the generated runtime files.
    script = ("from pathlib import Path; f=Path('/qa/media-admission.json').open('rb'); "
              "print(f.read(257).decode())")
    try:
        observed = run(['docker', 'exec', names.anchor, 'python', '-c', script], timeout=5)
        return decode_marker(observed.stdout)
    except (ValueError, TypeError, OSError, subprocess.SubprocessError):
        return admission_fields('unknown')


def media_failure(raw, names):
    from qa_diagnostic import decode_failure, failure, admission_fields
    observed = read_admission(names)
    try:
        result = decode_failure(raw)
        verified = result['admission'] == observed['admission'] and observed['admission'] != 'unknown'
        if not verified:
            result.update(admission_fields('unknown'))
        return {**result, 'admission_marker_verified': verified}
    except (ValueError, TypeError):
        return {**failure(Exception(), 'unknown', observed['admission']),
                'admission_marker_verified': observed['admission'] != 'unknown'}


def execute(qa_image):
    names = Names('userio-qa-' + uuid.uuid4().hex[:16])
    owned = []
    stage = 'image_identity'
    try:
        actual, volumes = inspect_image(IMAGE)
        if actual != image_id(qa_image) or volumes:
            raise ValueError('QA image identity or volume mismatch')
        synapse, declared = inspect_image(SYNAPSE)
        if not declared <= {'/data'}:
            raise ValueError('unexpected Synapse image volume')
        livekit, declared = inspect_image(LIVEKIT)
        if declared:
            raise ValueError('unexpected LiveKit image volume')
        stage = 'network_create'
        run(network_argv(names))
        owned.append(['docker', 'network', 'rm', names.network])
        stage = 'scratch_create'
        run(volume_argv(names))
        owned.append(['docker', 'volume', 'rm', names.scratch])
        stage = 'namespace_anchor'
        # Names are generated only for this one ephemeral workflow attempt.
        owned.append(['docker', 'rm', '-f', names.anchor])
        run(anchor_argv(names, actual))
        stage = 'network_isolation'
        address = verify_network(names)
        for role, image in (('prepare', actual), ('synapse', synapse), ('livekit', livekit)):
            stage = role
            owned.append(['docker', 'rm', '-f', names.role(role)])
            run(container_argv(names, role, image, address), timeout=60)
        stage = 'media'
        owned.append(['docker', 'rm', '-f', names.role('media')])
        # Exactly one actual call scenario. A timeout/UNKNOWN/failure must
        # never cause a second start; cleanup only this disposable stand.
        completed = run(container_argv(names, 'media', actual, address), timeout=240, check=False)
        if completed.returncode:
            return {**media_failure(completed.stdout, names), 'stage': stage,
                    'qa_image_id': actual, 'synapse_image_id': synapse, 'livekit_image_id': livekit}
        result = media_receipt(completed.stdout)
        if read_admission(names)['admission'] != 'completed':
            raise ValueError('completed admission marker missing')
        return {**result, 'admission_marker_verified': True, 'qa_image_id': actual, 'synapse_image_id': synapse,
                'livekit_image_id': livekit, 'network_internal': True, 'default_route_absent': True}
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        from qa_diagnostic import failure
        admission = read_admission(names)['admission'] if stage == 'media' else 'not_attempted'
        return {**failure(error, 'unknown', admission), 'stage': stage,
                'admission_marker_verified': stage == 'media' and admission != 'unknown'}
    finally:
        for command in reversed(owned):
            try:
                # Remove only a resource bearing this attempt's unique
                # label. A collision or failed create cannot delete another
                # fixture or an unrelated resource.
                kind = command[1] if command[1] in ('network', 'volume') else 'container'
                inspected = run(['docker', kind, 'inspect', command[-1]], timeout=10, check=False)
                if inspected.returncode == 0:
                    data = json.loads(inspected.stdout)
                    labels = data[0].get('Config', {}).get('Labels') if kind == 'container' else data[0].get('Labels')
                    if (labels or {}).get(OWNER_LABEL) == names.prefix:
                        run(command, timeout=15, check=False)
            except (OSError, ValueError, TypeError, KeyError, IndexError, subprocess.SubprocessError):
                pass


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--image-id', required=True)
    parser.add_argument('--receipt', required=True, type=Path)
    args = parser.parse_args()
    if (os.environ.get('GITHUB_ACTIONS') != 'true' or os.environ.get('RUNNER_OS') != 'Linux'
            or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted'
            or os.environ.get('GITHUB_RUN_ATTEMPT') != '1'):
        raise SystemExit('first-attempt GitHub-hosted Linux QA runner required')
    result = execute(args.image_id)
    args.receipt.write_text(json.dumps(result, sort_keys=True, separators=(',', ':')) + '\n')
    print(json.dumps(result, sort_keys=True), flush=True)
    raise SystemExit(0 if result['result'] == 'PASS' else 1)


if __name__ == '__main__':
    main()
