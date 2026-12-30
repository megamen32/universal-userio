"""Legacy MAX MCP no-content finalization on fictional stored fallback only."""
import json
from pathlib import Path
from types import SimpleNamespace
import pytest
from universal_userio.mcp_surface import UserIOMcpSurface
from test_rust_max_message_projection_reference import stored_projection
from test_rust_max_task_reply_reference import reference

ROOT=Path(__file__).resolve().parents[1]
FIXTURE=ROOT/"rust/userio-read-store/tests/fixtures/max_mcp_media.json"


def run(arguments,*,remove_images=False,add_audio=True):
    def augment(db):
        if remove_images:
            db.execute("DELETE FROM message_attachments WHERE kind='image'")
        if add_audio:
            db.execute("""INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,transcription_status)
                VALUES ('fixture-owner','max','fixture-in',7,'voice','audio/ogg','audio.ogg',44,'pending')""")
    def finalize(store,service,scope,result):
        surface=SimpleNamespace(_store=store,_service=service)
        surface._attach_task_reply_associations=UserIOMcpSurface._attach_task_reply_associations.__get__(surface)
        return UserIOMcpSurface._include_read_media(surface,result,arguments=arguments,
                    principal=SimpleNamespace(user_id=scope["user_id"]))
    return reference("fixture-owner",False,True,True,
        lambda store,db,scope:stored_projection(store,db,scope,augment=augment,finalize=finalize))


def test_opt_out_exact_legacy_media_disposition_and_scope():
    result=run({"include_images":False})
    assert result==json.loads(FIXTURE.read_text())
    assert [a["attachment_idx"] for a in result["media_delivery"]]==[7,1]
    assert "_mcp_content_blocks" not in result
    assert result["message"]["task_reply_association"]["status"]=="linked"


def test_default_no_images_does_not_require_download():
    result=run({},remove_images=True)
    assert len(result["media_delivery"])==1
    assert result["media_delivery"][0]["audio_bytes_included"] is False
    assert result["media_delivery"][0]["transcription_status"]=="pending"
    assert run({},remove_images=True,add_audio=False)["media_delivery"]==[]


def test_invalid_flag_is_explicit_value_error_before_any_media_action():
    with pytest.raises(ValueError,match="include_images must be a boolean"):
        run({"include_images":None})
