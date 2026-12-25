"""Mount and credential-rotation regressions using only synthetic metadata."""
import io
from types import SimpleNamespace

import pytest

from test_agentcall_archive_ingress import CALL, fixture_source
from test_agentcall_archive_push import AUTH, Boundary, boundary, frame, synthetic_mount, Bomb
from universal_userio.http_api import handler


def test_existing_unmounted_directory_is_not_an_archive_mount(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    boundary.mountinfo = synthetic_mount(boundary.root.parent, fstype='overlay')
    assert boundary.root.is_dir()
    assert boundary.call(frame(source))[0] == 503
    assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_missing_explicit_operator_mount_setting_is_denied(boundary, tmp_path, monkeypatch):
    _, _, source = fixture_source(tmp_path)
    monkeypatch.delenv('USERIO_ARCHIVE_PUSH_MOUNT', raising=False)
    boundary.cls = handler(boundary.service, token='synthetic-service-fixture')
    assert boundary.call(frame(source))[0] == 503
    assert not list(boundary.root.iterdir()) and not boundary.attempts


@pytest.mark.parametrize('kind,opts,superopts', [('overlay','rw','rw'), ('tmpfs','rw','rw'),
                                                 ('ext4','ro','rw'), ('ext4','rw','ro')])
def test_ephemeral_or_read_only_mount_is_denied(boundary, tmp_path, kind, opts, superopts):
    _, _, source = fixture_source(tmp_path)
    boundary.mountinfo = synthetic_mount(boundary.root, fstype=kind, options=opts, superoptions=superopts)
    assert boundary.call(frame(source))[0] == 503
    assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_parent_mount_requires_exact_explicit_approval_and_no_nested_overmount(boundary, tmp_path, monkeypatch):
    _, _, source = fixture_source(tmp_path)
    boundary.mountinfo = synthetic_mount(boundary.root.parent)
    assert boundary.call(frame(source))[0] == 503
    monkeypatch.setenv('USERIO_ARCHIVE_PUSH_MOUNT', str(boundary.root.parent))
    boundary.cls = handler(boundary.service, token='synthetic-service-fixture')
    boundary.mountinfo += synthetic_mount(boundary.root, mount_id=89, fstype='tmpfs')
    assert boundary.call(frame(source))[0] == 503
    boundary.mountinfo = synthetic_mount(boundary.root.parent)
    assert boundary.call(frame(source))[0] == 202


def test_mount_identity_change_during_transfer_cannot_commit(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    data = frame(source)
    class ChangedMount(io.BytesIO):
        def read1(self, n=-1):
            value = super().read1(n)
            if self.tell() == len(data):
                boundary.mountinfo = synthetic_mount(boundary.root, mount_id=99)
            return value
    assert boundary.call(length=len(data), stream=ChangedMount(data))[0] == 503
    assert not (boundary.root / CALL).exists() and not boundary.attempts


def test_duplicate_or_malformed_mountinfo_fails_closed(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    good = synthetic_mount(boundary.root)
    for bad in (good + synthetic_mount(boundary.root, mount_id=89), good + 'corrupt\n'):
        boundary.mountinfo = bad
        assert boundary.call(frame(source))[0] == 503
        assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_escaped_mountpoint_parser_is_exact(tmp_path):
    from universal_userio.agentcall_archive_mount import verified_mount
    parent = tmp_path / 'approved path\\segment'
    parent.mkdir()
    root = parent / 'recordings'
    root.mkdir()
    info = synthetic_mount(parent)
    assert verified_mount(root, str(parent), info).mountpoint == str(parent)
    with pytest.raises(OSError):
        verified_mount(root, str(root), info)
    with pytest.raises(OSError):
        verified_mount(root, str(parent), info.replace(r'\040', r'\041'))


def test_rotated_token_colliding_with_outbound_connector_cannot_upload(boundary, tmp_path):
    credential_file = tmp_path / 'outbound-token'
    credential_file.write_text('synthetic-other-outbound')
    boundary.service.connector_registry.registrations[('fixture', 'outbound')] = (
        SimpleNamespace(_token_file=str(credential_file)),)
    credential_file.write_text(AUTH.removeprefix('Bearer '))
    assert boundary.call(length=12, stream=Bomb()) == (403, {'error': 'archive_scope_denied'})
    assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_mount_device_mismatch_or_missing_kernel_metadata_refused(boundary, tmp_path, monkeypatch):
    _, _, source = fixture_source(tmp_path)
    import re
    boundary.mountinfo = re.sub(r'^(\d+ \d+) \d+:\d+', r'\1 999:999', boundary.mountinfo)
    assert boundary.call(frame(source))[0] == 503
    from universal_userio import agentcall_archive_push as push
    def unavailable():
        raise OSError('synthetic private mount detail')
    monkeypatch.setattr(push, 'read_mountinfo', unavailable)
    status, error = boundary.call(length=12, stream=Bomb())
    assert status == 503 and 'synthetic private mount detail' not in str(error)
    assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_nested_mount_inside_archive_scope_is_denied(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    child = boundary.root / 'synthetic-submount'
    child.mkdir()
    boundary.mountinfo += synthetic_mount(child, mount_id=89)
    assert boundary.call(frame(source))[0] == 503
    assert list(boundary.root.iterdir()) == [child] and not boundary.attempts


def test_rotated_unreadable_outbound_credential_fails_closed(boundary, tmp_path):
    unavailable = tmp_path / 'missing-outbound-token'
    boundary.service.connector_registry.registrations[('fixture', 'outbound')] = (
        SimpleNamespace(_token_file=str(unavailable)),)
    status, error = boundary.call(length=12, stream=Bomb())
    assert status == 503 and error == {'error': 'archive_temporarily_unavailable'}
    assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_ambiguous_cross_tenant_account_identity_is_denied(boundary, tmp_path):
    from test_agentcall_archive_push import ACCOUNT
    _, _, source = fixture_source(tmp_path)
    other, _ = boundary.store.create_user('synthetic-other', 'synthetic-fixture-only')
    boundary.store.register_account(account_id=ACCOUNT, provider='phone', display_name='fixture',
                                    can_read=True, can_reply=False, credential_ref='other-fixture', user_id=other.user_id)
    assert boundary.call(frame(source))[0] == 403
    assert not list(boundary.root.iterdir()) and not boundary.attempts
