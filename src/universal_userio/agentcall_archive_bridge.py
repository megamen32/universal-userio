"""Bounded private subprocess transport; archive processing is native Rust."""
import json
import os
import select
import subprocess
import time

ARCHIVE_HELPER = '/usr/local/bin/userio-agentcall-archive'
CHUNK = 65536


class ArchiveConflict(ValueError):
    """Existing receipt or archive cannot be replaced."""


class NativeArchive:
    def __init__(self, operation):
        self.child = subprocess.Popen([ARCHIVE_HELPER, operation], stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.input = self.child.stdin.fileno()
        self.output = self.child.stdout.fileno()
        os.set_blocking(self.input, False)
        os.set_blocking(self.output, False)
        self.deadline = time.monotonic() + 120
        self.buffer = bytearray()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def close(self):
        self.child.stdin.close()
        try:
            self.child.wait(timeout=2)
        except subprocess.TimeoutExpired:
            self.child.kill()
            self.child.wait()
        self.child.stdout.close()

    def wait(self, *, reading):
        remaining = self.deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError('archive bridge deadline')
        rd, wr, _ = select.select([self.output] if reading else [],
                                  [] if reading else [self.input], [], remaining)
        if not (rd or wr):
            raise TimeoutError('archive bridge deadline')

    def send(self, data):
        view = memoryview(data)
        while view:
            self.wait(reading=False)
            try:
                count = os.write(self.input, view)
            except BlockingIOError:
                continue
            except BrokenPipeError:
                self.expect('unexpected')
                raise OSError('native archive pipe closed') from None
            view = view[count:]

    def send_json(self, value):
        self.send(json.dumps(value, separators=(',', ':')).encode() + b'\n')

    def read(self):
        self.wait(reading=True)
        return os.read(self.output, CHUNK)

    def expect(self, status):
        while b'\n' not in self.buffer:
            if len(self.buffer) >= CHUNK:
                raise OSError('native archive control too large')
            chunk = self.read()
            if not chunk:
                raise OSError('native archive control unavailable')
            self.buffer.extend(chunk)
        line, _, rest = self.buffer.partition(b'\n')
        self.buffer = bytearray(rest)
        if len(line) >= CHUNK:
            raise OSError('native archive control too large')
        value = json.loads(line)
        if value.get('status') == 'error':
            error = {'scope': PermissionError, 'invalid': ValueError,
                     'collision': ArchiveConflict}.get(value.get('code'), OSError)
            raise error('native archive rejected request')
        if value.get('status') != status:
            raise OSError('unexpected native archive control')
        return value

    def relay(self, stream, length):
        read = getattr(stream, 'read1', stream.read)
        remaining = length
        while remaining:
            if time.monotonic() >= self.deadline:
                raise TimeoutError('archive bridge deadline')
            data = read(min(CHUNK, remaining))
            if not data or len(data) > remaining:
                raise ValueError('incomplete archive frame')
            self.send(data)
            remaining -= len(data)

    def command(self, instruction, status):
        self.send(instruction.encode() + b'\n')
        self.expect(status)

    def frame(self, length):
        try:
            remaining = length
            while remaining:
                data = bytes(self.buffer) if self.buffer else self.read()
                self.buffer.clear()
                if not data or len(data) > remaining:
                    raise OSError('native archive producer length mismatch')
                remaining -= len(data)
                yield data
            if self.read() or self.child.wait(timeout=2) != 0:
                raise OSError('native archive producer failure')
        finally:
            self.close()
