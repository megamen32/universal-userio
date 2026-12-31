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


def test_registrar_selects_available_backup(tmp_path):
    source = Path(os.environ.get("GSM2SIP_FAILOVER_SOURCE", str(SOURCE)))
    command = compile_kotlin([source, ROOT / "tests/gsm2sip/FailoverScenario.kt"], tmp_path / "policy.jar")
    result = subprocess.run(command, capture_output=True, text=True, timeout=15)
    assert result.returncode == 0, result.stdout + result.stderr
