from pathlib import Path
import json,re,sqlite3
from test_rust_bounded_context_final_budget_reference import legacy_budget
ROOT=Path(__file__).resolve().parents[1]
MODULE=ROOT/"rust/userio-read-store/src/bounded_context_descriptor_producer.rs"
NATIVE=ROOT/"rust/userio-read-store/src/bounded_context_descriptor_producer_tests.rs"

def sql(name):
    return re.search(r'const '+name+r': &str = "(.*?)";',MODULE.read_text(),re.S).group(1)

def test_actual_scoped_sql_and_legacy_wire_without_body_or_file_columns():
    db=sqlite3.connect(":memory:")
    db.executescript("CREATE TABLE messages(user_id,conversation_id,source,message_id,sender,deleted_at,received_at); CREATE TABLE message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,attachment_id);")
    db.executemany("INSERT INTO messages VALUES (?,?,?,?,?,?,?)",[
        ("fictional-a","canonical","local","last","Toy",None,1700000000.125),
        ("fictional-b","canonical","local","last","other",None,1700000000.125)])
    db.executemany("INSERT INTO message_attachments VALUES (?,?,?,?,?,?,?,?,?)",[
        ("fictional-a","local","last",2,"document",None,"Toy",0,""),
        ("fictional-a","local","last",1,"image","image/toy","a",None,None),
        ("fictional-b","local","last",0,"foreign",None,"other",None,None),
        ("fictional-a","other","last",0,"wrong-source",None,"other",None,None)])
    assert db.execute(sql("SENDER_SQL"),("fictional-a","canonical",1,"local","last")).fetchone()==("Toy",)
    assert db.execute(sql("SENDER_SQL"),("fictional-b","canonical",1,"local","last")).fetchone() is None
    cursor=db.execute(sql("DESCRIPTOR_SQL"),("fictional-a","local","last"))
    attachments=[dict(zip([c[0] for c in cursor.description],r)) for r in cursor]
    assert [a["idx"] for a in attachments]==[1,2]
    fixture={"message_rowid":7,"source":"local","message_id":"last","sender":"Toy","direction":"incoming","received_at":1700000000.125,"body":"","attachments":attachments}
    _,wires=legacy_budget([fixture],1000)
    expected=re.search(r'r#"(\{"message_rowid":7.*?\})"#',NATIVE.read_text()).group(1)
    assert wires==[expected]

def test_shared_python_float_vector_reference_and_no_duplicate_formatter():
    vectors=json.loads((ROOT/"rust/userio-read-store/tests/fixtures/ordinary_history_float_vectors.json").read_text())
    import struct
    for v in vectors:
        assert repr(struct.unpack(">d", bytes.fromhex(v["bits"]))[0])==v["python_repr"]
    old=(ROOT/"rust/userio-read-store/src/ordinary_history_draft_details.rs").read_text()
    assert "python_float_wire::python_float" in old
    assert "fn python_float(" not in old
    assert "python_float(value)" in (ROOT/"rust/userio-read-store/src/bounded_context_metadata_wire.rs").read_text()
