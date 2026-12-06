"""Convert a Telegram Desktop tdata copy into a fresh GramJS session.

The command is intentionally a small, composable re-auth primitive. It never
prints the tdata, the 2FA password, or the resulting session. The caller owns
the final authenticated import through the connector's normal import path.
"""

from __future__ import annotations

import argparse
import asyncio
import os
import subprocess
import tempfile
import shlex
from pathlib import Path


def copy_tdata(host: str, port: int, source: str, target: Path) -> None:
    target.mkdir(mode=0o700)
    remote = f"tar -C {shlex.quote(source)} -cf - ."
    command = ["ssh", "-o", "BatchMode=yes", "-p", str(port), host, remote]
    with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as process:
        assert process.stdout is not None
        extract = subprocess.run(["tar", "-C", str(target), "-xf", "-"], stdin=process.stdout,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
        process.stdout.close()
        status = process.wait()
    if extract.returncode or status:
        raise RuntimeError("telegram desktop data is unavailable")


async def convert(path: Path, password: str) -> str:
    from opentele2.api import API, CreateNewSession
    from opentele2.td import TDesktop
    from opentele2.tl.configs import StringSession

    desktop = TDesktop(basePath=str(path), api=API.TelegramDesktop)
    client = await desktop.ToTelethon(session=StringSession(), flag=CreateNewSession,
                                      password=password, api=API.TelegramDesktop,
                                      auto_post_login=False, receive_updates=False)
    try:
        if not await client.is_user_authorized():
            raise RuntimeError("telegram desktop data is not authorized")
        return client.session.save()
    finally:
        await client.disconnect()


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", default=os.environ.get("USERIO_TELEGRAM_REAUTH_HOST", "macbook-m1-node"))
    parser.add_argument("--port", type=int, default=int(os.environ.get("USERIO_TELEGRAM_REAUTH_SSH_PORT", "2222")))
    parser.add_argument("--tdata", default=os.environ.get("USERIO_TELEGRAM_REAUTH_TDATA_PATH", "~/Library/Application Support/Telegram Desktop/tdata"))
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    password = os.environ.get("USERIO_TELEGRAM_ACCOUNT14_2FA", "")
    if not password:
        raise SystemExit("USERIO_TELEGRAM_ACCOUNT14_2FA is required")
    with tempfile.TemporaryDirectory(prefix="userio-telegram-tdata-") as temporary:
        target = Path(temporary) / "tdata"
        copy_tdata(args.host, args.port, args.tdata, target)
        session = asyncio.run(convert(target, password))
        args.output.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        args.output.write_text(session, encoding="utf-8")
        args.output.chmod(0o600)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
