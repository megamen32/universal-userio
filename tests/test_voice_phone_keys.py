"""Keys that the phone reports as events reach the call; nothing about them reaches GPT Admin or the log."""
import asyncio
import json
import re
import subprocess
import sys
from pathlib import Path

import test_voice_dot as line

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src/universal_userio/voice"))
import agentcall_phone_keys as phone_keys  # noqa: E402

access, dot = line.access, line.dot
modules = line.modules


def test_events_become_keys_and_the_digits_stay_here(tmp_path, monkeypatch, capsys):
    (tmp_path / "fastagent.config.yaml").write_text(json.dumps(
        {"mcp": {"servers": {"agentcall": {"env": {"GPTADMIN_MCP_URL": "http://hub", "GPTADMIN_MCP_TOKEN": "t"}}}}}))
    monkeypatch.setenv("AGENTCALL_PHONE_KEYS", "127.0.0.1 shell:phone")
    sent = []
    monkeypatch.setattr(phone_keys, "gptadmin_exec", lambda code, keys: sent.append((code, keys)))

    async def scenario():
        closed = asyncio.Event()

        async def phone(reader, writer):
            try:
                writer.write(b"--------- beginning of main\nDTMF Event: 7 Volume: 0 Duration: 20 Endbit: 0\n"
                             b"DTMF Event: 7 Volume: 0 Duration: 50 Endbit: 1\nDTMF Event: 11 Volume: 0 Duration: 50 Endbit: 1\n")
                await reader.read()
            finally:
                writer.close()
                await writer.wait_closed()
                closed.set()

        keys = []
        listener = phone_keys.PhoneKeys(keys.append)
        # Reserve a port without listening: the stand-in starts after the client.
        async with await asyncio.start_server(phone, "127.0.0.1", 0, start_serving=False) as server:
            port = server.sockets[0].getsockname()[1]
            monkeypatch.setattr(phone_keys.random, "randint", lambda *_: port)
            listener.start(str(tmp_path))
            try:
                await asyncio.sleep(0.4)
                await server.start_serving()
                while len(keys) < 2:
                    await asyncio.sleep(0.02)
            finally:
                listener.close()
                await asyncio.gather(listener.task, return_exceptions=True)
            await asyncio.wait_for(closed.wait(), 2)
        return keys

    assert asyncio.run(asyncio.wait_for(scenario(), 10)) == ["7", "#"]
    assert len(sent) == 1 and "shell:phone" in sent[0][0] and sent[0][1]["GPTADMIN_MCP_TOKEN"] == "t"
    assert re.fullmatch(r"\[agentcall\] phone keys connected after=\d+\.\ds\n", capsys.readouterr().err)


def test_without_a_phone_nothing_starts(monkeypatch):
    monkeypatch.delenv("AGENTCALL_PHONE_KEYS", raising=False)
    listener = phone_keys.PhoneKeys()
    listener.start("/nowhere")
    assert listener.task is None
    listener.close()


def test_the_command_survives_two_shells():
    command = phone_keys.phone_command("192.0.2.1", 4000).replace("su -c", "sh -c", 1)
    assert subprocess.run(["sh", "-n", "-c", command]).returncode == 0
    inner = subprocess.run(["sh", "-c", "su() { printf '%s' \"$2\"; }; " + phone_keys.phone_command("192.0.2.1", 4000)],
                           capture_output=True, text=True).stdout
    assert inner.startswith("timeout 7200 toybox nc -l -s 192.0.2.1 -p 4000 sh -c ")


def test_a_key_event_during_the_talk_calls_the_assistant():
    phone = phone_keys.PhoneKeys()

    async def act(caller):
        await asyncio.sleep(0.1)
        phone.on_key("5")
        await asyncio.sleep(0.1)
        phone.on_key("0")

    outcome, _ = line.call(line.echo, act, phone=phone)
    assert outcome == "key"


def test_the_code_is_counted_once_from_events_and_tones():
    entry = access.CodeEntry()
    entry.event("9")  # nobody asked for a code yet
    entry.begin()
    for key, low, high in (("1", 697, 1209), ("3", 697, 1477), ("#", 941, 1477)):
        for part in line.tone(low, high, 5) + [bytes(320)] * 3:
            entry.hear(part)
        entry.event(key)
    assert entry.digits == "13" and entry.finished


def test_a_broken_link_is_made_again(tmp_path, monkeypatch, capsys):
    (tmp_path / "fastagent.config.yaml").write_text(json.dumps({"mcp": {"servers": {"agentcall": {"env": {}}}}}))
    monkeypatch.setenv("AGENTCALL_PHONE_KEYS", "127.0.0.1 shell:phone")
    monkeypatch.setattr(phone_keys, "gptadmin_exec", lambda code, keys: None)

    async def scenario():
        calls, keys = [], []

        async def phone(reader, writer):
            calls.append(1)
            try:
                if len(calls) > 1:
                    writer.write(b"DTMF Event: 0 Volume: 0 Duration: 50 Endbit: 1\n")
                    await reader.read()
            finally:
                writer.close()
                await writer.wait_closed()

        async with await asyncio.start_server(phone, "127.0.0.1", 0) as server:
            port = server.sockets[0].getsockname()[1]
            monkeypatch.setattr(phone_keys.random, "randint", lambda *_: port)
            listener = phone_keys.PhoneKeys(keys.append)
            listener.start(str(tmp_path))
            try:
                while not keys:
                    await asyncio.sleep(0.02)
            finally:
                listener.close()
                await asyncio.gather(listener.task, return_exceptions=True)
        return len(calls), keys

    assert asyncio.run(asyncio.wait_for(scenario(), 10)) == (2, ["0"])
    assert "link broke" in capsys.readouterr().err
