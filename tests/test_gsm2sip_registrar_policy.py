import os
from pathlib import Path
import shutil
import subprocess

import pytest

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "src/universal_userio/voice/android/gsm2sip/PublicSipEndpoints.kt"


def compile_kotlin(sources, output):
    kotlinc = shutil.which("kotlinc")
    if kotlinc:
        subprocess.run([kotlinc, *map(str, sources), "-include-runtime", "-d", str(output)], check=True, timeout=60)
        return ["java", "-jar", str(output)]
    cache = Path.home() / ".gradle/caches/modules-2/files-2.1"
    compiler = sorted(cache.glob("org.jetbrains.kotlin/kotlin-compiler-embeddable/*/*/*.jar"))
    if not compiler or not shutil.which("java"):
        if os.environ.get("GITHUB_ACTIONS") == "true":
            pytest.fail("Kotlin/JVM compiler unavailable on the public CI runner")
        pytest.skip("Kotlin/JVM compiler unavailable")
    version = compiler[-1].name.removeprefix("kotlin-compiler-embeddable-").removesuffix(".jar")
    jars = [compiler[-1]]
    for artifact, pin in (("kotlin-stdlib", version), ("kotlin-script-runtime", version),
                          ("kotlin-reflect", version), ("trove4j", "1.0.20200330"),
                          ("annotations", "13.0"), ("kotlinx-coroutines-core-jvm", "1.6.4")):
        matches = sorted(cache.glob(f"*/{artifact}/{pin}/*/{artifact}-{pin}.jar"))
        if matches:
            jars.append(matches[0])
    cp = os.pathsep.join(map(str, jars))
    classes = output.with_suffix("")
    subprocess.run(["java", "-Xmx384m", "-cp", cp, "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
                    "-no-stdlib", "-no-reflect", "-classpath", cp, "-d", str(classes),
                    *map(str, sources)], check=True, timeout=60)
    return ["java", "-Xmx128m", "-cp", os.pathsep.join([str(classes), cp]), "FailoverScenarioKt"]


@pytest.fixture(scope="module")
def scenario_command(tmp_path_factory):
    output = tmp_path_factory.mktemp("gsm2sip") / "policy.jar"
    return compile_kotlin([SOURCE, ROOT / "tests/gsm2sip/FailoverScenario.kt"], output)


@pytest.mark.parametrize("scenario", ["timeout", "www-auth", "proxy-auth", "network-change", "cooling"])
def test_registrar_selection(scenario_command, scenario):
    result = subprocess.run([*scenario_command, scenario], capture_output=True, text=True, timeout=15)
    assert result.returncode == 0, result.stdout + result.stderr
    assert result.stdout.strip() == f"PASS: {scenario}"
