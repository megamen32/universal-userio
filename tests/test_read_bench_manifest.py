from pathlib import Path
import sys
sys.path.insert(0,str(Path(__file__).resolve().parents[1] / "scripts"))


def test_read_manifest_excludes_only_mutation_or_provider():
    from run_read_bench import partition_manifest
    manifest = [
        {"name":"userio.accounts.add","annotations":{"readOnlyHint":True}},
        {"name":"userio.meetings.telemost.get","annotations":{"readOnlyHint":True}},
        {"name":"future.local.read","annotations":{"readOnlyHint":True}},
        {"name":"write","annotations":{"readOnlyHint":False}},
    ]
    selected, excluded = partition_manifest(manifest)
    assert selected == ["future.local.read","userio.accounts.add"]
    assert excluded == {"userio.meetings.telemost.get":"provider-backed meeting read"}
