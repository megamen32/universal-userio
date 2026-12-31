"""Original SDK child result publication on its parent-reserved private file."""
import os
import json
from pathlib import Path
import stat
import tempfile
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_voice_sdk_history_writer_for,native_voice_sdk_history_reader_for,
)

MAX_HISTORY=8*1024*1024


def _identity(metadata):
    return metadata.st_dev,metadata.st_ino


def _private_empty(metadata):
    return (stat.S_ISREG(metadata.st_mode) and stat.S_IMODE(metadata.st_mode)==0o600
            and metadata.st_uid==os.geteuid() and metadata.st_nlink==1 and metadata.st_size==0)


def _same_bytes(fd,payload):
    view=memoryview(payload)
    return all(os.pread(fd,min(65536,len(view)-offset),offset)==view[offset:offset+65536]
               for offset in range(0,len(view),65536))


class SdkHistoryTarget:
    def __init__(self,path):
        self.path=Path(path)
        evaluate=configured_read_evaluator()
        self.writer=None if evaluate is None else native_voice_sdk_history_writer_for(evaluate)
        if evaluate is not None and self.writer is None:raise CoreBindingError()
        self.descriptor=None

    def __enter__(self):
        fd=os.open(self.path,os.O_RDONLY|os.O_NOFOLLOW)
        try:
            observed=os.fstat(fd)
            if not _private_empty(observed):raise ValueError("SDK result file is not the reserved private empty file")
            self.descriptor=fd
            self.identity=_identity(observed)
            return self
        except BaseException:
            os.close(fd);raise

    def __exit__(self,*args):
        if self.descriptor is not None:os.close(self.descriptor)
        self.descriptor=None

    def publish(self,payload):
        if self.descriptor is None or not payload or len(payload)>MAX_HISTORY:
            raise ValueError("call history capacity exceeded; no tool turn receipt admitted")
        fd,temporary=tempfile.mkstemp(prefix=self.path.name+".",suffix=".tmp",dir=self.path.parent)
        try:
            with os.fdopen(fd,"w+b",buffering=0 if self.writer else 65536) as stream:
                if self.writer is None:
                    stream.write(payload);stream.flush();os.fsync(stream.fileno())
                else:
                    got=self.writer(stream,payload)
                    if type(got) is not int or got!=len(payload):raise ValueError("invalid native SDK history write")
                observed=os.fstat(stream.fileno())
                if observed.st_size!=len(payload) or not _same_bytes(stream.fileno(),payload):
                    raise ValueError("invalid SDK history write readback")
                if _identity(Path(temporary).stat(follow_symlinks=False))!=_identity(observed):
                    raise ValueError("SDK history temporary identity changed")
                original=os.fstat(self.descriptor)
                current=self.path.stat(follow_symlinks=False)
                if (not _private_empty(original) or not _private_empty(current)
                        or _identity(original)!=self.identity or _identity(current)!=self.identity):
                    raise ValueError("SDK result reservation changed")
                os.replace(temporary,self.path)
                retained=self.path.stat(follow_symlinks=False)
                if _identity(retained)!=_identity(observed) or not _same_bytes(stream.fileno(),payload):
                    raise ValueError("invalid retained SDK history")
                directory=os.open(self.path.parent,os.O_RDONLY|os.O_DIRECTORY)
                try:os.fsync(directory)
                finally:os.close(directory)
        finally:Path(temporary).unlink(missing_ok=True)

def _observation(metadata):
    return (_identity(metadata),metadata.st_uid,metadata.st_mode,metadata.st_nlink,
            metadata.st_size,metadata.st_mtime_ns,metadata.st_ctime_ns)


def read_sdk_history(path):
    evaluate=configured_read_evaluator()
    reader=None if evaluate is None else native_voice_sdk_history_reader_for(evaluate)
    if evaluate is not None and reader is None:raise CoreBindingError()
    path=Path(path)
    fd=os.open(path,os.O_RDONLY|os.O_NOFOLLOW)
    with os.fdopen(fd,"rb",buffering=0) as stream:
        before=os.fstat(stream.fileno())
        if (not stat.S_ISREG(before.st_mode) or stat.S_IMODE(before.st_mode)!=0o600
                or before.st_uid!=os.geteuid() or before.st_nlink!=1
                or not 0<before.st_size<=MAX_HISTORY):
            raise ValueError("invalid private SDK history")
        payload=os.pread(stream.fileno(),before.st_size,0) if reader is None else reader(stream)
        if (type(payload) is not bytes or len(payload)!=before.st_size
                or not _same_bytes(stream.fileno(),payload)
                or _observation(os.fstat(stream.fileno()))!=_observation(before)
                or _observation(path.stat(follow_symlinks=False))!=_observation(before)):
            raise ValueError("invalid retained SDK history readback")
    value=json.loads(payload)
    messages=value.get("messages") if isinstance(value,dict) else None
    if not isinstance(messages,list) or not all(isinstance(item,dict) for item in messages):
        raise ValueError("invalid SDK history messages")
    return messages
