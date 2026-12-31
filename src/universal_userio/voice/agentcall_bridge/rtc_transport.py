"""Private Matrix and Telegram worker subprocess adapters."""

from __future__ import annotations

import asyncio
import json
import os



class RTCTransport:
    async def stream_matrix_transport(self, request, reader, writer):
        """A fixed transport worker inherits this voice service's config/budget.

        UserIO's HTTP sandbox does not acquire phone TTS leases or reconstruct
        voice credentials. Closing this private control stream ends only its
        owned Matrix participant, never a telephone channel or foreign job.
        """
        if getattr(self, '_matrix_transport_busy', False) or getattr(self, '_telegram_transport_busy', False):
            raise RuntimeError('a voice transport is already active')
        self._matrix_transport_busy = True
        process = forward = closed = None
        try:
            call = request.get('call') or {}
            duration = call.get('max_seconds')
            if type(duration) is not int or not 30 <= duration <= 600:
                raise ValueError('invalid Matrix transport duration')
            env = dict(os.environ, PYTHONPATH='/opt/universal-userio/src',
                       USERIO_MATRIX_RTC_AUTH_URL=str(request['rtc_auth_url']))
            process = await asyncio.create_subprocess_exec(
                '/opt/universal-userio/.venv/bin/python', '-m', 'universal_userio.matrix_call_worker',
                stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, env=env)
            process.stdin.write((json.dumps(request, ensure_ascii=False)+'\n').encode())
            await process.stdin.drain()
            async def control():
                while True:
                    line = await reader.readline()
                    if not line: break
                    if len(line)>65536: raise ValueError('Matrix control exceeds limit')
                    if json.loads(line).get('type') != 'matrix_crypto_result':
                        raise ValueError('unsupported Matrix control frame')
                    process.stdin.write(line); await process.stdin.drain()
                process.stdin.close()
            async def relay():
                while True:
                    line = await process.stdout.readline()
                    if not line: break
                    if len(line)>65536: raise ValueError('Matrix transport event exceeds limit')
                    json.loads(line)  # Only the fixed worker's JSONL event contract.
                    writer.write(line); await writer.drain()
                await process.wait()
            forward = asyncio.create_task(relay())
            closed = asyncio.create_task(control())
            await asyncio.wait((forward, closed), timeout=duration+240,
                               return_when=asyncio.FIRST_COMPLETED)
        finally:
            if process is not None and process.returncode is None:
                process.terminate()
                try: await asyncio.wait_for(process.wait(), timeout=self.config.request_timeout+10)
                except asyncio.TimeoutError: process.kill(); await process.wait()
            # EOF asks the owned worker to stop; its terminal frame can
            # still be buffered after process.wait. Keep the output relay
            # alive for a bounded drain before cancelling or closing it.
            if forward is not None and not forward.done():
                try: await asyncio.wait_for(asyncio.shield(forward), timeout=5)
                except Exception: pass  # The original cleanup below collects transport failures.
            for task in (forward, closed):
                if task is not None and not task.done(): task.cancel()
            await asyncio.gather(*(t for t in (forward, closed) if t is not None), return_exceptions=True)
            self._matrix_transport_busy = False
            writer.close()
            try: await writer.wait_closed()
            except (BrokenPipeError, ConnectionResetError): pass

    async def stream_matrix_answer_transport(self, request, reader, writer):
        """Answer one admitted incoming Matrix call with the Secretary SDK.

        The runtime detected the call and handed it over this private control
        stream. This host answers as the called account, joins the call and
        runs the existing Secretary brain; the terminal receipt goes back to
        the runtime. No dialing, no second caller, no incident context.
        """
        if getattr(self, '_matrix_transport_busy', False) or getattr(self, '_telegram_transport_busy', False):
            raise RuntimeError('a voice transport is already active')
        self._matrix_transport_busy = True
        try:
            if __package__ == 'agentcall_bridge':  # Standalone voice payload.
                from matrix_call_answer_worker import answer_incoming_call
            else:
                from ..matrix_call_answer_worker import answer_incoming_call
            receipt = await answer_incoming_call(
                request, self.config, broker=self.event_broker,
                writer=writer, control_reader=reader)
            writer.write((json.dumps(receipt, ensure_ascii=False) + '\n').encode())
            await writer.drain()
        except Exception as error:
            writer.write((json.dumps({'type': 'error', 'error': type(error).__name__}) + '\n').encode())
            await writer.drain()
        finally:
            self._matrix_transport_busy = False
            writer.close()
            try:
                await writer.wait_closed()
            except (BrokenPipeError, ConnectionResetError):
                pass

    async def stream_telegram_transport(self, request, reader, writer):
        """Fixed native Telegram worker, bidirectional private JSONL control.

        Reuses this gateway's environment and finite cgroup. The parent UserIO
        owns account-bound MTProto RPCs; the worker never receives session keys.
        """
        if getattr(self, '_matrix_transport_busy', False) or getattr(self, '_telegram_transport_busy', False):
            raise RuntimeError('a voice transport is already active')
        call = request.get('call') or {}
        duration = call.get('max_seconds')
        if (type(duration) is not int or not 30 <= duration <= 600
            or not call.get('admission_id') or not call.get('history_account_ref')):
            raise ValueError('invalid account-bound Telegram transport')
        self._telegram_transport_busy = True
        process = upstream = downstream = None
        try:
            process = await asyncio.create_subprocess_exec(
                '/opt/universal-userio/telegram-call-runtime/bin/python', '-m',
                'universal_userio.telegram_call_worker', stdin=asyncio.subprocess.PIPE,
                stdout=asyncio.subprocess.PIPE, limit=65536,
                env=dict(os.environ, PYTHONPATH='/opt/universal-userio/src'))
            process.stdin.write((json.dumps(request, ensure_ascii=False)+'\n').encode())
            await process.stdin.drain()
            async def send():
                while True:
                    line = await reader.readline()
                    if not line: break
                    if len(line)>65536: raise ValueError('Telegram input exceeds limit')
                    frame = json.loads(line)
                    if frame.get('type') not in {'rpc_result','telegram_update','hangup'}:
                        raise ValueError('unsupported Telegram control frame')
                    process.stdin.write(line); await process.stdin.drain()
                process.stdin.close()
            async def receive():
                while True:
                    line = await process.stdout.readline()
                    if not line: break
                    if len(line)>65536: raise ValueError('Telegram event exceeds limit')
                    json.loads(line)
                    writer.write(line); await writer.drain()
                await process.wait()
            upstream, downstream = asyncio.create_task(send()), asyncio.create_task(receive())
            # Keep the gateway alive for120s ringing and60s media negotiation,
            # plus preparation and the independent conversation budget.
            done, _ = await asyncio.wait((upstream, downstream), timeout=duration+340,
                                        return_when=asyncio.FIRST_COMPLETED)
            for task in done: task.result()
        finally:
            if process is not None and process.returncode is None:
                process.terminate()
                try: await asyncio.wait_for(process.wait(), timeout=self.config.request_timeout+10)
                except asyncio.TimeoutError: process.kill(); await process.wait()
            for task in (upstream, downstream):
                if task is not None and not task.done(): task.cancel()
            await asyncio.gather(*(t for t in (upstream, downstream) if t is not None), return_exceptions=True)
            self._telegram_transport_busy = False
            writer.close()
            try: await writer.wait_closed()
            except (BrokenPipeError, ConnectionResetError): pass
