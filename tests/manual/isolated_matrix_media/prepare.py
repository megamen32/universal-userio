"""Create new ephemeral Synapse and SFU configuration in one pod volume."""
import json
import os
from pathlib import Path
import secrets

from fixture import DOMAIN, require_namespace


def create_configs(root, pod_ip):
    root = Path(root)
    if any((root / name).exists() for name in ('synapse.json', 'livekit.json')):
        raise RuntimeError('fresh_pod_volume_required')
    # JSON is a YAML subset accepted by both services. No credential appears in logs,
    # arguments, environment variables, source files, or Kubernetes objects.
    os.umask(0o077)
    synapse = {
        'server_name': DOMAIN, 'report_stats': False, 'pid_file': str(root / 'synapse.pid'),
        'listeners': [{'port': 18765, 'tls': False, 'type': 'http', 'bind_addresses': ['127.0.0.1'],
                       'resources': [{'names': ['client', 'openid'], 'compress': False}]}],
        'database': {'name': 'sqlite3', 'args': {'database': str(root / 'matrix.db')}},
        'media_store_path': str(root / 'media'), 'signing_key_path': str(root / 'signing.key'),
        'enable_registration': True, 'enable_registration_without_verification': True,
        'registration_requires_token': False, 'allow_guest_access': False,
        'federation_domain_whitelist': [], 'trusted_key_servers': [],
        'macaroon_secret_key': secrets.token_urlsafe(32), 'form_secret': secrets.token_urlsafe(32),
        'enable_metrics': False, 'log_config': str(root / 'logging.json'),
    }
    # Avoid access-token query strings and credentials in HTTP logs.
    logging = {'version': 1, 'handlers': {'null': {'class': 'logging.NullHandler'}},
               'root': {'handlers': ['null'], 'level': 'CRITICAL'}}
    # Advertise the pod IP for ICE. No Service, hostPort, TURN or egress.
    # Both RTC clients share this network namespace; policy denies other pods.
    livekit = {'port': 18766, 'bind_addresses': ['127.0.0.1'],
               'rtc': {'node_ip': pod_ip, 'use_external_ip': False, 'tcp_port': 18767,
                       'udp_port': 18768, 'enable_loopback_candidate': True},
               'keys': {'qa': secrets.token_urlsafe(48)}, 'logging': {'level': 'error'}}
    for name, value in (('synapse.json', synapse), ('logging.json', logging), ('livekit.json', livekit)):
        with (root / name).open('x') as out:
            json.dump(value, out)


if __name__ == '__main__':
    import ipaddress
    require_namespace(os.environ.get('QA_NAMESPACE'))
    create_configs('/qa', str(ipaddress.IPv4Address(os.environ['QA_POD_IP'])))
