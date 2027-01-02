"""Prerecorded acknowledgement bank."""

from __future__ import annotations

from pathlib import Path
import json
import os
import random

from .pcm import _require_real_pcm, wav_to_native_pcm


def load_wait_prompts() -> tuple[tuple[str, bytes], ...]:
    bank = Path(os.environ.get('AGENTCALL_ASSET_ROOT', '/usr/local/lib/agentcall')) / 'wait-prompts'
    rows = json.loads((bank / "manifest.json").read_text())
    if len(rows) != 30:
        raise ValueError("expected 30 prerecorded wait phrases")
    return tuple(
        (row["text"], _require_real_pcm(
            wav_to_native_pcm((bank / row["file"]).read_bytes()), "prepared-wait", row["text"]
        )) for row in rows
    )


class Acknowledgements:
    """Random bag: every phrase is used once before any is reused."""
    def __init__(self, prompts):
        self.prompts = tuple(prompts)
        if not self.prompts:
            raise ValueError("empty acknowledgement bank")
        self.remaining = []
        self.last = None

    def next(self):
        if not self.remaining:
            self.remaining = list(range(len(self.prompts)))
            random.shuffle(self.remaining)
            if len(self.remaining) > 1 and self.remaining[-1] == self.last:
                self.remaining[0], self.remaining[-1] = self.remaining[-1], self.remaining[0]
        self.last = self.remaining.pop()
        return self.prompts[self.last]
