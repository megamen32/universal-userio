"""Fictional existing owner metadata and SQLite public VFS reference."""
from pathlib import Path
import ctypes as C
import ctypes.util
import re
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"

def test_same_connection_source_no_writes_or_separate_read_witness():
    parent=(RUST/"private_path_writer.rs").read_text()
    child=RUST/"private_path_writer_owner.rs"
    assert child.exists()
    src=child.read_text()
    assert "mod owner_preflight;" in parent
    assert "SQLITE_FCNTL_FILE_POINTER" in src and "SQLITE_FCNTL_VFS_POINTER" in src and "xRead" in src
    assert "EARLIEST_CONFIGURED_QUERY" in src and "validate_existing_owner_catalogue" in src
    assert src.count("recheck_path_scope()") >= 2
    for forbidden in ("open_with_flags", "Connection::open", "execute(", "execute_batch(", ".commit(", "PRAGMA ", "ReadStore::", "VerifiedConfiguredOwner", "password_", "token_hash"):
        assert forbidden not in src

def test_exact_existing_owner_query_reference():
    source=(RUST/"earliest_owner_bootstrap_observation.rs").read_text()
    query=re.search(r'EARLIEST_CONFIGURED_QUERY: &str = r#"(.*?)"#;', source, re.S)[1]
    db=sqlite3.connect(":memory:")
    db.executescript("CREATE TABLE settings(key TEXT,value TEXT);CREATE TABLE users(id TEXT,username TEXT,role TEXT,created_at REAL);")
    db.execute("INSERT INTO settings VALUES('service_owner_user_id','toy-a')")
    db.execute("INSERT INTO users VALUES('toy-a','toy','owner',1)")
    assert db.execute(query).fetchall()==[("toy-a","toy-a","toy","owner","toy-a",1.0,1)]
    db.execute("INSERT INTO users VALUES('toy-b','other','owner',1)")
    assert db.execute(query).fetchone()[-1]==2
    db.execute("UPDATE users SET created_at=0 WHERE id='toy-b'")
    assert db.execute(query).fetchone()[4]=="toy-b"
    db.execute("INSERT INTO settings VALUES('service_owner_user_id','absent')")
    assert len(db.execute(query).fetchall())==2


def test_sqlite_public_existing_file_header_read_before_sql(tmp_path):
    lib=C.CDLL(ctypes.util.find_library("sqlite3"))
    lib.sqlite3_open_v2.argtypes=[C.c_char_p,C.POINTER(C.c_void_p),C.c_int,C.c_char_p]
    lib.sqlite3_open_v2.restype=C.c_int
    lib.sqlite3_file_control.argtypes=[C.c_void_p,C.c_char_p,C.c_int,C.c_void_p]
    lib.sqlite3_file_control.restype=C.c_int
    lib.sqlite3_prepare_v2.argtypes=[C.c_void_p,C.c_char_p,C.c_int,C.POINTER(C.c_void_p),C.c_void_p]
    lib.sqlite3_prepare_v2.restype=C.c_int
    lib.sqlite3_step.argtypes=[C.c_void_p]
    lib.sqlite3_step.restype=C.c_int
    lib.sqlite3_finalize.argtypes=[C.c_void_p]
    lib.sqlite3_finalize.restype=C.c_int
    lib.sqlite3_close.argtypes=[C.c_void_p]
    lib.sqlite3_close.restype=C.c_int
    class Methods(C.Structure):
        _fields_=[("version",C.c_int),("close",C.c_void_p),("read",C.c_void_p)]
    class File(C.Structure):
        _fields_=[("methods",C.POINTER(Methods))]
    reader=C.CFUNCTYPE(C.c_int,C.POINTER(File),C.c_void_p,C.c_int,C.c_longlong)
    query=re.search(r'EARLIEST_CONFIGURED_QUERY: &str = r#"(.*?)"#;', (RUST/"earliest_owner_bootstrap_observation.rs").read_text(), re.S)[1]
    for wal in (False,True):
        path=tmp_path/("fictional-wal" if wal else "fictional-rollback")
        db=sqlite3.connect(path)
        if wal: assert db.execute("PRAGMA journal_mode=WAL").fetchone()==("wal",)
        db.executescript("CREATE TABLE settings(key TEXT,value TEXT);CREATE TABLE users(id TEXT,username TEXT,role TEXT,created_at REAL);"
                         "INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');"
                         "INSERT INTO users VALUES('fictional-owner','fictional-name','owner',1);")
        db.commit()
        db.close()
        sidecars=[Path(str(path)+suffix) for suffix in ("-wal","-shm","-journal")]
        assert not any(p.exists() for p in sidecars)
        before=path.read_bytes()
        handle=C.c_void_p()
        assert lib.sqlite3_open_v2(str(path).encode(),C.byref(handle),0x2|0x01000000|0x00040000,b"unix")==0
        try:
            file=C.POINTER(File)()
            assert lib.sqlite3_file_control(handle,b"main",7,C.byref(file))==0
            assert 1<=file.contents.methods.contents.version<=3
            buffer=C.create_string_buffer(100)
            assert reader(file.contents.methods.contents.read)(file,buffer,100,0)==0
            assert buffer.raw[:16]==b"SQLite format 3\x00"
            assert buffer.raw[18:20]==(b"\x02\x02" if wal else b"\x01\x01")
            if not wal:
                statement=C.c_void_p()
                assert lib.sqlite3_prepare_v2(handle,query.encode(),-1,C.byref(statement),None)==0
                try:
                    assert lib.sqlite3_step(statement)==100
                    assert lib.sqlite3_step(statement)==101
                finally:
                    assert lib.sqlite3_finalize(statement)==0
                second=C.create_string_buffer(100)
                assert reader(file.contents.methods.contents.read)(file,second,100,0)==0
                assert second.raw==buffer.raw
            # Unsupported stored WAL must be screened before any SQL.
            assert not any(p.exists() for p in sidecars)
        finally:
            assert lib.sqlite3_close(handle)==0
        assert path.read_bytes()==before
