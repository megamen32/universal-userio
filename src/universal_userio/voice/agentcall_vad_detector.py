"""Selected existing per-call VAD owner; capture timestamps/effects stay outside."""
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_vad_detector_for,
)


def create_vad_detector(legacy, threshold, start_frames, soft_threshold,
                        soft_start_frames, end_silence_frames, max_frames):
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return legacy(threshold=threshold, start_frames=start_frames,
                      soft_threshold=soft_threshold, soft_start_frames=soft_start_frames,
                      end_silence_frames=end_silence_frames, max_frames=max_frames)
    native = native_voice_vad_detector_for(evaluate)
    if native is None:
        raise CoreBindingError()
    return native(threshold, start_frames, soft_threshold, soft_start_frames,
                  end_silence_frames, max_frames)
