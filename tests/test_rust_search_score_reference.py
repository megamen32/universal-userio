"""Exact binary64 display-score golden from the existing Python search._hit rule."""
import json
import math
import struct
import sys
from pathlib import Path

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/search_score_rounding.json"


def bits(value):
    return struct.pack(">d", value).hex()


def value(hex_bits):
    return struct.unpack(">d", bytes.fromhex(hex_bits))[0]


def cases():
    seeds = {
        "zero": 0.0, "negative_zero": -0.0, "exact": 1.0,
        "fuzzy": 0.33333333333333, "semantic": 0.7898765432109,
        "tiny_positive": math.ulp(0.0), "tiny_negative": -math.ulp(0.0),
        "smallest_normal": sys.float_info.min, "maximum": sys.float_info.max,
        "minimum": -sys.float_info.max, "large_integer": 2.0**53,
        "large_fraction": 2.0**31 + 0.125,
    }
    # Exactly representable decimal half-ties plus binary approximations that
    # are often incorrectly rounded by multiplying first.
    for index, tie in enumerate((0.0078125, 0.0234375, 0.0000005, 0.1234565,
                                 0.1234575, 0.9999995, 1.2345675)):
        for sign in (-1, 1):
            center = tie * sign
            for tag, item in (("below", math.nextafter(center, -math.inf)),
                              ("center", center),
                              ("above", math.nextafter(center, math.inf))):
                seeds[f"tie_{index}_{sign}_{tag}"] = item
    return [{"name": name, "input_bits": bits(item),
             "rounded_bits": bits(round(float(item), 6))}
            for name, item in seeds.items()]


def test_exact_python_rounding_reference():
    fixture = json.loads(FIXTURE.read_text())
    assert fixture == cases()
    for case in fixture:
        assert case["rounded_bits"] == bits(round(float(value(case["input_bits"])), 6))


if __name__ == "__main__":
    print(json.dumps(cases(), indent=2))
