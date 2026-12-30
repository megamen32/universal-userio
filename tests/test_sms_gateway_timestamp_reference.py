"""Actual Python aware timestamps and explicit fictitious local context.
Never call timestamp() on a naive datetime or inspect the host timezone.
"""
from datetime import datetime, timedelta, timezone
from pathlib import Path
import json
import struct
import pytest

FIXTURE=Path(__file__).resolve().parents[1]/"rust/userio-core/tests/fixtures/sms_gateway_timestamps_v1.json"
CASES=json.loads(FIXTURE.read_text())

@pytest.mark.parametrize("case",CASES,ids=[c["raw"] for c in CASES])
def test_gateway_timestamp_reference(case):
    raw=case["raw"].replace("Z","+00:00")
    error=case.get("error")
    if error=="invalid":
        with pytest.raises(ValueError):
            datetime.fromisoformat(raw)
        return
    if error=="unsupported":
        # These spellings vary across the Python reference versions. The
        # deliberately narrow native codec refuses until each is proven.
        assert "expected_bits" not in case
        return
    dt=datetime.fromisoformat(raw)
    if error=="timezone":
        assert dt.tzinfo is None
        return
    if case["naive_offset_seconds"] is not None:
        assert dt.tzinfo is None
        dt=dt.replace(tzinfo=timezone(timedelta(seconds=case["naive_offset_seconds"])))
    assert dt.tzinfo is not None
    assert struct.pack(">d",dt.timestamp()).hex()==case["expected_bits"]

def test_seeded_exact_integer_rational_rounding_against_python_reference():
    # Python-only mirror of the new integer-rational algorithm, not a Rust
    # execution claim. A prior split-f64 draft differed by one ULP on
    # 1969-12-31T23:59:54.344776Z; now test broad deterministic epochs.
    import random

    def ratio(micros):
        if not micros:
            return bytes(8)
        n, d = abs(micros), 1_000_000
        e = n.bit_length() - d.bit_length()
        below = n < d << e if e >= 0 else n << -e < d
        if below:
            e -= 1
        q, r = divmod(n << (52-e), d)
        if r*2 > d or (r*2 == d and q & 1):
            q += 1
        if q == 1 << 53:
            q >>= 1
            e += 1
        bits = ((1 << 63) if micros < 0 else 0) | ((e+1023) << 52) | (q - (1 << 52))
        return bits.to_bytes(8, "big")

    epoch = datetime(1970, 1, 1, tzinfo=timezone.utc)
    rng = random.Random(31055)
    for i in range(5000):
        seconds = rng.randrange(-100,101) if i < 1000 else rng.randrange(-62135596800,253402300800)
        microsecond = rng.randrange(1000000)
        dt = epoch + timedelta(seconds=seconds,microseconds=microsecond)
        assert ratio(seconds*1000000+microsecond) == struct.pack(">d",dt.timestamp())
