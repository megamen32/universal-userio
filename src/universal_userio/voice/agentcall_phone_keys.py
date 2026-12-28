"""Keys pressed by the other side of a call, as the phone itself reports them.

In a 4G call a key does not travel as a tone: the phone gets it as a separate event, and the
gateway app passes on sound only. Android writes the event to its log, so for the time of the
call that log line is sent from the phone straight to this service. Nothing is installed on the
phone, and the digits do not pass through GPT Admin, which only starts the command.
"""
import asyncio
import json
import os
import random
import re
import shlex
import socket
import sys
import time
from pathlib import Path

from agentcall_gptadmin import gptadmin_exec

KEYS = "0123456789*#ABCD"
EVENT = re.compile(rb"DTMF Event: (\d+) .*Endbit: 1")
CALL_SECONDS = 7200


def phone_command(address: str, port: int) -> str:
    """Runs on the phone and ends when this side closes the connection or the log can no longer be read."""
    read = ("exec 3<&0; logcat -v raw -T \"$(date '+%m-%d %H:%M:%S.000')\" -e '^DTMF Event' -s StackIF:I & log=$!; "
            "cat <&3 > /dev/null & link=$!; "
            "while kill -0 $log && kill -0 $link; do sleep 2; done 2> /dev/null; kill $log $link 2> /dev/null")
    serve = f"timeout {CALL_SECONDS} toybox nc -l -s {address} -p {port} sh -c {shlex.quote(read)}"
    return f"su -c {shlex.quote(serve)}"


def hub_keys(home: str) -> dict:
    servers = json.loads((Path(home) / "fastagent.config.yaml").read_text())["mcp"]["servers"]
    return servers["agentcall"]["env"]


class PhoneKeys:
    """`on_key` gets every key; it may be changed during the call."""

    def __init__(self, on_key=None):
        self.on_key = on_key or (lambda key: None)
        self.task = None

    def start(self, home: str) -> None:
        place = os.environ.get("AGENTCALL_PHONE_KEYS", "")  # "<address of the phone> <its GPT Admin target>"
        if place:
            self.task = asyncio.create_task(self._run(*place.split(), home))

    def close(self) -> None:
        if self.task is not None:
            self.task.cancel()

    async def _run(self, address: str, target: str, home: str) -> None:
        for _ in range(5):  # a link that broke in the middle of a call is made again
            if not await self._once(address, target, home):
                return
            _log("phone keys link broke, connecting again")
            await asyncio.sleep(1)

    async def _once(self, address: str, target: str, home: str) -> bool:
        started, port = time.monotonic(), random.randint(20000, 59999)
        code = (f"return await mcp.sh({json.dumps(target)}, {json.dumps(phone_command(address, port))}, "
                f"{{timeout: {CALL_SECONDS + 60}}})")
        command = asyncio.create_task(asyncio.to_thread(lambda: gptadmin_exec(code, keys=hub_keys(home))))
        try:
            await self._listen(address, port, started)
            return True
        except Exception as error:
            _log(f"phone keys are not available ({type(error).__name__})")
            return False
        finally:
            command.add_done_callback(lambda task: task.cancelled() or task.exception())

    async def _listen(self, address: str, port: int, started: float) -> None:
        while True:
            try:
                reader, writer = await asyncio.wait_for(asyncio.open_connection(address, port), 3)
                break
            except (OSError, asyncio.TimeoutError):
                if time.monotonic() - started > 25:
                    raise
                await asyncio.sleep(0.3)
        link = writer.get_extra_info("socket")  # a phone that vanished is noticed in half a minute
        link.setsockopt(socket.SOL_SOCKET, socket.SO_KEEPALIVE, 1)
        for option, value in ((socket.TCP_KEEPIDLE, 10), (socket.TCP_KEEPINTVL, 5), (socket.TCP_KEEPCNT, 4)):
            link.setsockopt(socket.IPPROTO_TCP, option, value)
        _log(f"phone keys connected after={time.monotonic() - started:.1f}s")
        try:
            while line := await reader.readline():
                event = EVENT.match(line)
                if event and int(event[1]) < len(KEYS):
                    self.on_key(KEYS[int(event[1])])
        except OSError:
            pass
        finally:
            writer.close()


def _log(text: str) -> None:
    print(f"[agentcall] {text}", file=sys.stderr, flush=True)
