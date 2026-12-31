"""Call-scoped recording I/O and transcription handoff."""

import asyncio

from .events import _log, safe_event


class RecordingSession:
    def __init__(self, broker, call_id, peer_fields):
        self.broker = broker
        self.call_id = call_id
        self.peer_fields = peer_fields
        self.recorder = None
        self.writer = None
        self.failure_reported = False
        self.reports = []

    async def open(self, writer, *, incoming):
        try:
            from agentcall_recording import CallRecorder, RecordingWriter

            rates = {'sample_rate': writer.sample_rate} if getattr(writer, 'sample_rate', 8000) != 8000 else {}
            self.recorder = CallRecorder(
                self.call_id, 'incoming' if incoming else 'outgoing', self.peer_fields, **rates
            )
            self.writer = RecordingWriter(writer, self.recorder, self.report_failure)
            writer = self.writer
            self.report_failure()
        except Exception as error:
            _log(f'call={self.call_id} recording initialization failed={type(error).__name__}')
            await self.broker.emit(safe_event(
                'error', self.call_id,
                reason='Не удалось начать полную запись звонка. Разговор продолжается.',
                **self.peer_fields,
            ))
        return writer

    def report_failure(self):
        if self.recorder is None or not self.recorder.failure or self.failure_reported:
            return
        self.failure_reported = True
        self.reports.append(asyncio.create_task(self.broker.emit(safe_event(
            'error', self.call_id,
            reason='Не удалось полностью записать звонок. Разговор продолжается; неполная запись отмечена для проверки.',
            recordingFailure=self.recorder.failure, **self.peer_fields,
        ))))

    async def finish(self):
        if self.recorder is not None:
            try:
                if self.writer is not None:
                    self.writer.finish()
                manifest = await asyncio.to_thread(self.recorder.finish)
                self.report_failure()
            except Exception as error:
                self.recorder.fail(error)
                self.report_failure()
                manifest = None
                _log(f'call={self.call_id} recording finalization failed={type(error).__name__}')
            if manifest is not None:
                await self._submit(manifest)
        if self.reports:
            await asyncio.gather(*self.reports, return_exceptions=True)

    async def _submit(self, manifest):
        try:
            from agentcall_recording_transcribe import submit_transcription

            receipt = await asyncio.to_thread(submit_transcription, manifest)
            if not isinstance(receipt, dict) or receipt.get('status') not in {
                'QUEUED', 'PROCESSING', 'COMPLETE', 'INCOMPLETE',
            }:
                raise RuntimeError('transcription job not admitted; no replay')
            _log(f'call={self.call_id} recording finalized; transcription status={receipt["status"]}')
        except Exception as error:
            _log(f'call={self.call_id} transcription submission failed={type(error).__name__}')
            await self.broker.emit(safe_event(
                'error', self.call_id,
                reason='Запись звонка сохранена, но её расшифровка пока не запущена.',
                **self.peer_fields,
            ))
