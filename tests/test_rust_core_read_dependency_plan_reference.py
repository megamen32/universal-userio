"""Pure reference and structural guard; no runtime startup or voice effects."""
import ast
from dataclasses import asdict
import itertools
import json
from pathlib import Path
import re

from universal_userio.voice_runtime import voice_runtime_plan

ROOT = Path(__file__).resolve().parents[1]
READ_STORE = ROOT / "rust/userio-read-store"
FIXTURE = READ_STORE / "tests/fixtures/core_read_dependency_plan.json"
REQUIREMENTS = ("store_and_schema", "admission_boundary", "same_store_read_effects")


def test_reported_core_requirements_independent_of_existing_voice_plan():
    fixture = json.loads(FIXTURE.read_text())
    combinations = set()
    for core in fixture["core_cases"]:
        reported = core["reported"]
        assert tuple(reported) == REQUIREMENTS
        key = tuple(reported[requirement] for requirement in REQUIREMENTS)
        assert all(type(value) is bool for value in key)
        combinations.add(key)
        assert core["missing"] == [
            requirement for requirement in REQUIREMENTS if not reported[requirement]
        ]
    assert combinations == set(itertools.product((False, True), repeat=3))
    # The existing Python reference determines which optional workers may
    # start. Neither a disabled worker nor a configured worker supplies a
    # mandatory read dependency fact. No voice worker is imported here.
    for variant in fixture["voice_cases"]:
        assert asdict(voice_runtime_plan(variant["environment"])) == variant["expected"]


def test_native_plan_has_no_voice_or_readiness_activation():
    source = (READ_STORE / "src/core_read_dependency_plan.rs").read_text()
    implementation = source.split("#[cfg(test)]", 1)[0]
    assert re.findall(r"^use .+;$", implementation, re.M) == [
        "use crate::read_startup_config::ReadDependencyState;"
    ]
    assert not re.search(r"\b(?:std::|voice_runtime|open_read_dependencies|VerifiedReadAdmission)\b",
                         implementation)
    assert "ReadDependencyState::Unverified" in implementation
    # The current bootstrap is not composed with admitted owner reads.
    bootstrap = (ROOT / "rust/userio-native-server/src/lib.rs").read_text()
    # The current native bootstrap delegates both readiness entrypoints to
    # one fixed helper. Assert the exact fail-closed helper *and* both routes,
    # including success/failure of process path selection; do not infer
    # readiness from the helper name alone.
    code = re.sub(r"//[^\n]*", "", bootstrap)
    assert re.search(
        r'fn unavailable_readiness\(\)\s*->\s*Reply\s*\{\s*Reply\s*\{'
        r'\s*status:\s*503,\s*body:\s*json!\(\{\s*"status"\s*:\s*"unavailable",'
        r'\s*"error"\s*:\s*"dependencies_unavailable"\s*\}\),\s*\}\s*\}',
        code,
    )
    assert re.search(r'\("GET",\s*"/readyz"\)\s*=>\s*return unavailable_readiness\(\),', code)
    assert "mod read_store_startup;" in bootstrap
    assert "pub use read_store_startup::BootstrapRuntime;" in bootstrap
    startup = (ROOT / "rust/userio-native-server/src/read_store_startup.rs").read_text()
    startup_code = re.sub(r"//[^\n]*", "", startup)
    assert re.search(
        r'if\s*\(method,\s*path\)\s*==\s*\("GET",\s*"/readyz"\)\s*\{'
        r'\s*return unavailable_readiness\(\);\s*\}',
        startup_code,
    )


def test_existing_core_startup_is_not_guarded_by_voice_plan():
    source = (ROOT / "src/universal_userio/runtime.py").read_text()
    main = next(node for node in ast.parse(source).body
                if isinstance(node, ast.FunctionDef) and node.name == "main")
    positions = {}
    gates = {}
    for i, node in enumerate(main.body):
        if isinstance(node, ast.Assign):
            for target in node.targets:
                if isinstance(target, ast.Name):
                    positions[target.id] = i
        if isinstance(node, ast.If) and isinstance(node.test, ast.Attribute):
            if isinstance(node.test.value, ast.Name) and node.test.value.id == "voice_plan":
                gates[node.test.attr] = {
                    entry.module for entry in ast.walk(node)
                    if isinstance(entry, ast.ImportFrom)
                }
    # The ordinary store/service and HTTP binding are mandatory and assembled
    # separately from voice worker selection.
    assert all(positions[required] < positions["voice_plan"]
               for required in ("database_warmup", "service", "token", "server"))
    assert gates == {
        "matrix_inbound": {"matrix_inbound_calls"},
        "question_phone_drain": {"question_phone_gateway"},
        "telemost_recorder": {"telemost.meetings"},
    }
