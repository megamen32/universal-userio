"""Actual candidate command and immutable image evidence, no live Docker."""
from pathlib import Path
import pytest


def test_candidate_command_isolated_native_uid_no_live_mount_or_restart(tmp_path):
    from scripts.native_writer_candidate import candidate_create_command
    source,stage,evidence=[tmp_path/n for n in ("input","stage","evidence")]
    for directory in (source,stage,evidence): directory.mkdir()
    backup=source/"backup.sqlite";backup.write_bytes(b"fixture")
    live=tmp_path/"live";live.mkdir()
    args=candidate_create_command(
        image_id="sha256:"+"a"*64, revision="b"*40, backup=backup,
        backup_sha256="c"*64, stage_directory=stage, evidence_directory=evidence,
        intent_sha256="d"*64, live_mount=live, port=0,
    )
    assert args[:2]==["docker","create"]
    assert args[-8:]==["--serve-staged-writer","/stage-input/backup.sqlite","c"*64,
                       "/stage-db","/stage-evidence","d"*64,"--port","0"]
    assert args[args.index("--user")+1]=="65532:65532"
    assert args[args.index("--restart")+1]=="no"
    assert args[args.index("--cap-drop")+1]=="ALL" and "--read-only" in args
    assert args[args.index("--security-opt")+1]=="no-new-privileges"
    assert not any(str(live) in part for part in args)
    assert str(backup.parent) in next(v for v in args if "dst=/stage-input" in v)
    assert next(v for v in args if "dst=/stage-input" in v).endswith(",readonly")
    assert args[args.index("--env")+1]=="USERIO_API_TOKEN"
    with pytest.raises(RuntimeError):
        candidate_create_command(image_id="sha256:"+"a"*64,revision="b"*40,
            backup=backup,backup_sha256="c"*64,stage_directory=live,evidence_directory=evidence,
            intent_sha256="d"*64,live_mount=live,port=0)


def test_native_image_source_hash_manifest_exact_membership_and_digest():
    from scripts.native_writer_candidate import verify_source_manifest
    expected={"/opt/universal-userio/native-core-source/rust/userio-native-server/src/main.rs":"a"*64,
              "/opt/userio-telegram-grammers/Cargo.toml":"b"*64}
    raw="".join(digest+"  "+path+"\n" for path,digest in expected.items())
    verify_source_manifest(raw,expected)
    for invalid in (raw+raw.splitlines()[0]+"\n",raw.splitlines()[0]+"\n",raw.replace("a"*64,"c"*64)):
        with pytest.raises(RuntimeError): verify_source_manifest(invalid,expected)
