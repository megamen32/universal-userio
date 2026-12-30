"""Linux RSS comparison of synthetic pure consumers in the installed native wheel.

Each route/repeat uses a fresh isolated interpreter. Cold import/setup, first
workload, and warmed workload are reported separately. Measurements include
native and Python allocations, fixture input and retained output; they are NOT
a whole-backend/container footprint, allocator profiling, or a load test.
"""
from __future__ import annotations

import argparse
import gc
import hashlib
import json
import os
from pathlib import Path
import resource
import runpy
from statistics import median
import subprocess
import sys
import sysconfig
import tempfile

ROOT = Path(__file__).resolve().parents[1]
REPEATS = 3
ROUTES = {
    # "selected" means the configured pure consumer boundary; no provider I/O.
    "message_python": ("message", "python"),
    "message_selected_rows": ("message", "rust"),
    "message_unselected_batch": ("message", "rust"),
    "message_unselected_direct_batch": ("message", "rust"),
    "contact_python": ("contact", "python"),
    "contact_selected_direct": ("contact", "rust"),
    "search_python_cached_rows": ("search", "python"),
    "search_selected_rows": ("search", "rust"),
    "search_unselected_page_batch": ("search", "rust"),
}


def parse_status(text):
    values = {}
    for line in text.splitlines():
        key, sep, value = line.partition(":")
        if sep and key in ("VmRSS", "VmHWM"):
            number, unit = value.split()
            if unit != "kB":
                raise ValueError("unexpected proc RSS unit")
            values[key] = int(number)
    if set(values) != {"VmRSS", "VmHWM"}:
        raise ValueError("Linux proc RSS metrics unavailable")
    return values


def snapshot():
    values = parse_status(Path("/proc/self/status").read_text())
    return {
        "rss_kib": values["VmRSS"],
        "hwm_kib": values["VmHWM"],
        # Linux getrusage.ru_maxrss is KiB. HWM is used for phase reporting;
        # retain this independent process metric rather than subtracting it.
        "rusage_maxrss_kib": resource.getrusage(resource.RUSAGE_SELF).ru_maxrss,
    }


def phase_start():
    # Linux clear_refs=5 resets only THIS benchmark subprocess's resident
    # high-water mark to current RSS; no privilege, no other process, no memory
    # reclamation. Preserve already measured cold peaks separately. The
    # read-only fallback is an explicitly labeled lower bound, never a fake
    # allocator delta or an assertion of zero workload memory.
    reset = False
    try:
        Path("/proc/self/clear_refs").write_text("5\n")
        reset = True
    except OSError:
        pass
    return snapshot(), reset


def phase_extra(before, after, reset):
    if reset:
        return max(0, after["hwm_kib"] - before["rss_kib"])
    return max(0, after["hwm_kib"] - before["hwm_kib"])


def installed(path):
    resolved = Path(path).resolve()
    return any(resolved.is_relative_to(Path(sysconfig.get_path(name)).resolve())
               for name in ("platlib", "purelib"))


def search_row_workload(pages, rows, selected, route):
    # The selected native route now has a fresh bounded query-local score memo,
    # matching the actual search consumer. The Python cache remains unchanged.
    return pages["row_scores"](rows, selected,
                               use_query_cache=route == "search_selected_rows")[0]


def child(route):
    family, mode = ROUTES[route]
    os.environ["USERIO_CORE_READ_VALIDATION"] = mode
    initial = snapshot()
    # Read only synthetic fixtures from the existing parity tests; -I and the
    # temp working directory ensure the package itself is from the tested wheel.
    bulk = runpy.run_path(str(ROOT / "tests/test_rust_core_bulk_differential.py"))
    pages = (runpy.run_path(str(ROOT / "tests/test_rust_core_search_page_benchmark.py"))
             if family == "search" else None)
    import universal_userio
    from universal_userio.rust_core_binding import (
        configured_read_evaluator, native_batch_evaluator_for, native_contact_evaluator_for,
    )
    if not installed(universal_userio.__file__):
        raise AssertionError("not using installed UserIO wheel")
    common_import = snapshot()
    selected = configured_read_evaluator()
    native = sys.modules.get("_userio_core")
    if mode == "rust":
        if native is None or not installed(native.__file__) or selected is not native.evaluate:
            raise AssertionError("not using installed native core")
    elif selected is not None:
        raise AssertionError("Python reference mode was not selected")
    binding_import = snapshot()
    if family == "message":
        rows = list(bulk["message_rows"]())
        if route == "message_unselected_batch":
            from universal_userio.source_projection import canonical_message_batch
            companion = native_batch_evaluator_for(selected)
            if companion is not native.evaluate_batch:
                raise AssertionError("unselected message batch companion unavailable")
            def workload():
                return [("ok", pair) for pair in canonical_message_batch(companion, rows)]
        elif route == "message_unselected_direct_batch":
            from universal_userio.source_projection import canonical_message_direct_batch
            def workload():
                return [("ok", pair) for pair in canonical_message_direct_batch(selected, rows)]
        else:
            def workload():
                return bulk["projection_outcomes"](bulk["message_projection"], rows, selected)
    elif family == "contact":
        rows = list(bulk["contact_rows"]())
        def workload():
            return bulk["projection_outcomes"](bulk["contact_projection"], rows, selected)
    else:
        rows = pages["make_pages"]()
        if route == "search_unselected_page_batch":
            companion = native_batch_evaluator_for(selected)
            if companion is not native.evaluate_batch:
                raise AssertionError("unselected search batch companion unavailable")
            def workload():
                return pages["diagnostic_batch_scores"](rows, companion)
        else:
            def workload():
                return search_row_workload(pages, rows, selected, route)
    count = sum(map(len, rows)) if family == "search" else len(rows)
    if count != bulk["N"]:
        raise AssertionError("fixture count changed")
    gc.collect()
    fixture_ready = snapshot()
    cold_before, cold_reset = phase_start()
    result = workload()
    cold_after = snapshot()  # retain actual output, no hashing inside measurement
    del result
    gc.collect()
    steady_before, steady_reset = phase_start()
    result = workload()
    steady_after = snapshot()
    # Check the companion after the first real call so cold selection is not
    # accidentally prewarmed by the benchmark itself.
    if route == "contact_selected_direct" and native_contact_evaluator_for(selected) is not native.evaluate_contact:
        raise AssertionError("selected contact direct companion unavailable")
    # All measured samples are collected before the JSON parity digest can
    # allocate temporary encoded strings. Existing strict typed parity gates
    # remain authoritative; digest compares the exact ordered output values.
    count_out = len(result)
    output_sha = hashlib.sha256(json.dumps(
        result, ensure_ascii=False, sort_keys=True, allow_nan=False,
        separators=(",", ":"),
    ).encode()).hexdigest()
    checkpoints = (initial, common_import, binding_import, fixture_ready,
                   cold_before, cold_after, steady_before, steady_after)
    return {
        "route": route, "family": family, "count": count, "output_count": count_out,
        "output_sha256": output_sha, "native_module_loaded": native is not None,
        "snapshots": dict(zip(
            ("initial", "common_import", "binding_import", "fixture_ready",
             "cold_before", "cold_after", "steady_before", "steady_after"), checkpoints)),
        "process_peak_rss_kib": max(x["hwm_kib"] for x in checkpoints),
        "process_rusage_maxrss_kib": max(x["rusage_maxrss_kib"] for x in checkpoints),
        "cold_phase_reset": cold_reset, "steady_phase_reset": steady_reset,
        "cold_peak_extra_kib": phase_extra(cold_before, cold_after, cold_reset),
        "steady_peak_extra_kib": phase_extra(steady_before, steady_after, steady_reset),
        "steady_retained_rss_delta_kib": steady_after["rss_kib"] - steady_before["rss_kib"],
    }


def summary(samples, metric):
    values = [metric(x) for x in samples]
    return f"{median(values):g}[{min(values)},{max(values)}]"


def phase_lines(samples, phase):
    reset_key = f"{phase}_phase_reset"
    extra_key = f"{phase}_peak_extra_kib"
    reset = [x[reset_key] for x in samples]
    def peak(sample):
        return sample["snapshots"][f"{phase}_after"]["hwm_kib"]
    def extra(sample):
        return sample[extra_key]
    # VmHWM is a phase peak only if the subprocess successfully reset it.
    # Historical peaks and exact phase peaks must never share one median.
    if all(reset):
        return [f"phase_peak_rss={summary(samples, peak)} "
                f"phase_peak_extra_rss={summary(samples, extra)}"]
    if not any(reset):
        return [f"historical_hwm={summary(samples, peak)} "
                f"additional_historical_hwm_lower_bound={summary(samples, extra)}"]
    lines = ["mixed reset availability; individual phase records only"]
    for sample in samples:
        if sample[reset_key]:
            lines.append(f"reset=True phase_peak_rss={peak(sample)} "
                         f"phase_peak_extra_rss={extra(sample)}")
        else:
            lines.append(f"reset=False historical_hwm={peak(sample)} "
                         f"additional_historical_hwm_lower_bound={extra(sample)}")
    return lines


def run():
    if not sys.platform.startswith("linux"):
        raise RuntimeError("RSS benchmark requires Linux hosted wheel job")
    runs = {route: [] for route in ROUTES}
    with tempfile.TemporaryDirectory(prefix="userio-native-memory-") as cwd:
        for iteration in range(REPEATS):
            # Rotate routes reproducibly; never run multiple memory children
            # concurrently or include subprocess launcher RSS in measurements.
            routes = list(ROUTES)
            for route in routes[iteration:] + routes[:iteration]:
                complete = subprocess.run(
                    [sys.executable, "-I", __file__, "--child", route],
                    cwd=cwd, check=True, capture_output=True, text=True, timeout=30,
                )
                runs[route].append(json.loads(complete.stdout))
    for family in {spec[0] for spec in ROUTES.values()}:
        observed = [sample for route, samples in runs.items()
                    if ROUTES[route][0] == family for sample in samples]
        if len({(x["output_count"], x["output_sha256"]) for x in observed}) != 1:
            raise AssertionError(f"{family}: cross-process output parity mismatch")
    print("native RAM: KiB, median[min,max] of fresh independent processes; "
          "synthetic 1000 inputs, installed wheel; selected consumer vs unselected diagnostic; "
          "not whole-backend/allocator usage")
    for route, samples in runs.items():
        snap = lambda key: lambda sample: sample["snapshots"][key]["rss_kib"]
        metrics = (
            ("startup_rss", snap("initial")), ("common_import_rss", snap("common_import")),
            ("binding_rss", snap("binding_import")), ("fixture_rss", snap("fixture_ready")),
            ("process_peak", lambda x: x["process_peak_rss_kib"]),
            ("rusage_peak", lambda x: x["process_rusage_maxrss_kib"]),
            ("steady_baseline_rss", snap("steady_before")),
            ("steady_retained_delta", lambda x: x["steady_retained_rss_delta_kib"]),
        )
        print(f"native RAM {route}: count={samples[0]['count']} "
              f"output_count={samples[0]['output_count']} parity=PASS "
              f"native_loaded={samples[0]['native_module_loaded']} "
              + " ".join(f"{key}={summary(samples, get)}" for key, get in metrics))
        for phase in ("cold", "steady"):
            for line in phase_lines(samples, phase):
                print(f"native RAM {route} {phase}: {line}")


def self_test():
    assert parse_status("Name:\tfixture\nVmRSS:\t123 kB\nVmHWM:\t145 kB\n") == {
        "VmRSS": 123, "VmHWM": 145}
    before = {"rss_kib": 100, "hwm_kib": 125}
    after = {"rss_kib": 108, "hwm_kib": 130}
    assert phase_extra(before, after, True) == 30
    assert phase_extra(before, after, False) == 5
    assert phase_extra(before, {"hwm_kib": 125}, False) == 0
    def fixture(reset, peak, extra):
        return {"steady_phase_reset": reset, "steady_peak_extra_kib": extra,
                "snapshots": {"steady_after": {"hwm_kib": peak}}}
    exact = fixture(True, 130, 30)
    fallback = fixture(False, 180, 5)
    assert phase_lines([exact, fixture(True, 140, 40)], "steady") == [
        "phase_peak_rss=135[130,140] phase_peak_extra_rss=35[30,40]"]
    assert phase_lines([fallback, fixture(False, 190, 0)], "steady") == [
        "historical_hwm=185[180,190] additional_historical_hwm_lower_bound=2.5[0,5]"]
    assert phase_lines([exact, fallback], "steady") == [
        "mixed reset availability; individual phase records only",
        "reset=True phase_peak_rss=130 phase_peak_extra_rss=30",
        "reset=False historical_hwm=180 additional_historical_hwm_lower_bound=5"]
    assert len(ROUTES) == 9 and all(
        {mode for f, mode in ROUTES.values() if f == family} == {"python", "rust"}
        for family in ("message", "contact", "search"))
    print("memory benchmark helper self-test passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--child", choices=ROUTES)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
    elif args.child:
        print(json.dumps(child(args.child), ensure_ascii=False, sort_keys=True))
    else:
        run()
