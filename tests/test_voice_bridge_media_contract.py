"""External media contracts using real AudioSocket bytes, no provider or dial."""

import asyncio
import audioop
import struct
import uuid

import pytest

from universal_userio.voice import agentcall_realtime_bridge as bridge


@pytest.mark.parametrize("rate", bridge.AUDIO_RATES.values())
@pytest.mark.parametrize("target", [8000, 48000])
def test_native_resampling_keeps_legacy_bytes_and_stream_phase(rate, target):
    samples = [-32768, 32767, -1, 0, 12, 9876, -502, 800, -331, 4, 5]
    pcm = struct.pack("<" + "h" * len(samples), *samples)
    expected, actual = None, None
    chunks = [b"", pcm[:2], pcm[2:10], b"", pcm[10:20], pcm[20:]]
    for chunk in chunks:
        reference, expected = audioop.ratecv(chunk, 2, 1, rate, target, expected)
        converted, actual = bridge.resample_pcm16(chunk, rate, target, actual)
        assert actual == expected
        assert converted == reference


@pytest.mark.parametrize(
    "samples", [[], [-32768], [32767, -32768], [-1, 0, 1], [1, 3],
                [-32768] * 65536 + [32767]],
    ids=["empty", "dc-min", "bipolar", "one-quantum", "biased", "legacy-wrapped-bias"],
)
def test_native_levels_keep_legacy_vad_and_silence_values(samples):
    from universal_userio.voice.agentcall_bridge.pcm import pcm16_levels

    pcm = struct.pack("<" + "h" * len(samples), *samples)
    rms, peak, silent = pcm16_levels(pcm)
    assert rms == audioop.rms(pcm, 2)
    assert peak == audioop.max(pcm, 2)
    assert silent == (not pcm or audioop.max(audioop.bias(pcm, 2, -audioop.avg(pcm, 2)), 2) <= 1)


@pytest.mark.parametrize("kind", [0x10, 0x13, 0x16], ids=["phone", "wideband", "rtc"])
def test_wire_media_preserves_frames_playback_and_archive_with_bounded_capture(kind):
    async def exercise():
        rate = bridge.AUDIO_RATES[kind]
        payload = struct.pack("<hh", 1200, -1800) * (rate // 100)
        identity = uuid.uuid4().bytes

        class Writer:
            sample_rate = rate
            paces_audio = True

            def __init__(self):
                self.wire = bytearray(bridge.pack_audiosocket_frame(bridge.UUID_KIND, identity))

            def write(self, frame):
                self.wire.extend(frame)

            async def drain(self):
                pass

        class Archive:
            sample_rate = rate

            def __init__(self):
                self.pcm = bytearray()

            def incoming(self, pcm):
                self.pcm.extend(pcm)

        writer = Writer()
        archive = Archive()
        stopped = asyncio.Event()
        await bridge.send_pcm_stream(
            writer, iter([bridge.SpeechPCM(payload * 2, rate, applied_speed=1)]), stopped, speed=1,
        )
        frame = bytes([kind]) + struct.pack("!H", len(payload)) + payload
        assert bytes(writer.wire[19:]) == frame * 2
        writer.write(bridge.pack_audiosocket_frame(bridge.HANGUP_KIND))
        reader = bridge.BytesReader(bytes(writer.wire))
        assert await bridge.read_audiosocket_frame(reader) == (bridge.UUID_KIND, identity)

        queue = asyncio.Queue(maxsize=1)
        pump = asyncio.create_task(bridge.pump_audio(reader, queue, stopped, recorder=archive))
        played = [await asyncio.wait_for(queue.get(), 2) for _ in range(3)]
        await pump

        assert played[-1] is None
        assert stopped.is_set()
        assert archive.pcm == payload * 2
        assert b"".join(played[:-1]) == audioop.ratecv(payload * 2, 2, 1, rate, 8000, None)[0]

    asyncio.run(exercise())
