"""Source boundary and maintained SQLite path-open contract, toy files only."""
from pathlib import Path
import ctypes
import ctypes.util
import os
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"

def test_dormant_path_scope_guards_not_descriptor_or_activation():
    source=(RUST/"private_path_writer.rs").read_text()
    assert "mod private_path_writer;" in (RUST/"writer_startup_descriptor.rs").read_text()
    for part in ("select_current_process_writer_startup","effective_process()","getresuid","getresgid",
        "directory_policy","file_policy","0o700","0o600","STATX_MNT_ID_UNIQUE",
        "AT_SYMLINK_NOFOLLOW","AT_NO_AUTOMOUNT","stx_mnt_id","stx_nlink",
        "PROC_SUPER_MAGIC","/proc/self/task","/proc/self/fd","PriorDatabaseDescriptor",
        "SidecarPresent","-wal","-shm","-journal","open_with_flags_and_vfs",
        "SQLITE_OPEN_READ_WRITE","SQLITE_OPEN_NOFOLLOW","SQLITE_OPEN_PRIVATE_CACHE",
        'is_readonly("main")',"connection.path()","MissingSameDescriptorProof",
        "MissingJournalModeProof","MissingOwnerBootstrapProof"):
        assert part in source
    for forbidden in ("SQLITE_OPEN_CREATE","SQLITE_OPEN_URI","openat(","File::open","OpenOptions::",
        "execute(","execute_batch(","query_row(","PRAGMA ","commit(","open_writer_descriptor("):
        assert forbidden not in source
    assert "private_path_writer" not in (RUST/"read_startup_dependencies.rs").read_text()

def test_pinned_sqlite_normal_open_flags_on_existing_fictional_database_only(tmp_path):
    library=ctypes.CDLL(ctypes.util.find_library("sqlite3"))
    library.sqlite3_libversion_number.restype=ctypes.c_int
    assert library.sqlite3_libversion_number()>=3031000
    library.sqlite3_open_v2.argtypes=[ctypes.c_char_p,ctypes.POINTER(ctypes.c_void_p),ctypes.c_int,ctypes.c_char_p]
    library.sqlite3_open_v2.restype=ctypes.c_int
    library.sqlite3_db_readonly.argtypes=[ctypes.c_void_p,ctypes.c_char_p]
    library.sqlite3_db_readonly.restype=ctypes.c_int
    library.sqlite3_close.argtypes=[ctypes.c_void_p]
    library.sqlite3_close.restype=ctypes.c_int
    path=tmp_path/"fictional-existing.sqlite3"
    with sqlite3.connect(path) as fixture:
        fixture.execute("CREATE TABLE fixture_only(x TEXT)")
    fixture.close()
    os.chmod(path,0o600)
    def open_path(candidate):
        db=ctypes.c_void_p()
        # sqlite3.h: READWRITE|NOFOLLOW|PRIVATECACHE, never CREATE or URI.
        rc=library.sqlite3_open_v2(os.fsencode(candidate),ctypes.byref(db),0x2|0x01000000|0x00040000,b"unix")
        try:
            if rc==0: assert library.sqlite3_db_readonly(db,b"main")==0
            return rc
        finally:
            if db: assert library.sqlite3_close(db)==0
    before=path.stat()
    assert open_path(path)==0
    after=path.stat()
    assert (before.st_dev,before.st_ino,before.st_size)==(after.st_dev,after.st_ino,after.st_size)
    assert not any((tmp_path/(path.name+suffix)).exists() for suffix in ("-wal","-shm","-journal"))
    missing=tmp_path/"missing.sqlite3"
    assert open_path(missing)!=0 and not missing.exists()
    link=tmp_path/"fictional-link"
    link.symlink_to(path)
    assert open_path(link)!=0
