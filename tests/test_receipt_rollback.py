import importlib.util
import json
from pathlib import Path
import pytest


@pytest.fixture
def release():
    p = Path(__file__).resolve().parents[1] / 'scripts/container_release.py'
    spec = importlib.util.spec_from_file_location('receipt_rollback_test', p)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_validate_exact_receipt_baseline_and_exited_candidate(release):
    old = {'Id': 'old', 'Image': 'oldimage', 'Config': {'Image': 'oldtag'}, 'HostConfig': {}, 'Mounts': []}
    baseline = {'backend': old}
    receipt = {'status': 'installed', 'container_id': 'candidate', 'image_id': 'newimage', 'previous_image_id': 'oldimage'}
    candidate = {'Id': 'candidate', 'Image': 'newimage', 'State': {'Status': 'exited'}}
    assert release.validate_receipt_rollback(baseline, receipt, candidate, 'oldimage')['Id'] == 'old'
    for changed in ({**candidate, 'Id': 'newer'}, {**candidate, 'Image': 'newer'},
                    {**candidate, 'State': {'Status': 'restarting'}}):
        with pytest.raises(RuntimeError):
            release.validate_receipt_rollback(baseline, receipt, changed, 'oldimage')
    with pytest.raises(RuntimeError):
        release.validate_receipt_rollback(baseline, receipt, candidate, 'different')
