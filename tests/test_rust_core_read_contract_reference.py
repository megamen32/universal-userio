"""Cross-language core read-contract reference, no providers or network.

Normal Python test exercises the existing active ConnectorRegistry code.
The optional CLI explicitly runs one compiled Rust binary for all fixture
commands; no production call site is switched by this test.
"""
from pathlib import Path
import json
import subprocess

from universal_userio.connector_contract import ConnectorError, ConnectorRegistry

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/read_contract_v1.json"


def cases():
    return json.loads(FIXTURE.read_text(encoding="utf-8"))["cases"]


def test_python_reference_read_contract_exact_cases():
    rows = cases()
    assert len(rows) == 34
    for case in rows:
        class Connector:
            def capabilities(self):
                return [case["operation"]]

            def execute(self, request):
                return {"version":1,"request_id":request["request_id"],"ok":True,"result":case["result"]}

        registry = ConnectorRegistry({("fixture-user", case["account_ref"]):[Connector()]})
        try:
            if case["operation"] == "channels.read":
                registry.read("fixture-user",case["account_ref"],case["target"])
            else:
                registry.history("fixture-user",case["account_ref"],case["target"])
            valid = True
        except ConnectorError:
            valid = False
        assert valid == case["valid"], case["name"]


def verify_compiled_stdio(binary):
    rows = cases()
    commands = []
    for index, case in enumerate(rows):
        read = case["operation"] == "channels.read"
        payload = {"target":case["target"],"result":case["result"]}
        if not read:
            payload["account_ref"] = case["account_ref"]
        commands.append({"version":1,"request_id":f"fixture-{index}",
                         "operation":"read.validate_one" if read else "history.validate_stored",
                         "input":payload})
    # One common local runtime instance for all calls, not per-operation RPC.
    result = subprocess.run([str(Path(binary).resolve())],
        input="".join(json.dumps(command,ensure_ascii=False)+"\n" for command in commands),
        capture_output=True,text=True,check=True,timeout=15)
    responses = [json.loads(line) for line in result.stdout.splitlines()]
    assert len(responses) == len(rows)
    for response, command, case in zip(responses,commands,rows):
        assert response == {"version":1,"request_id":command["request_id"],"ok":True,
                            "result":{"valid":case["valid"]}}, case["name"]


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary")
    options = parser.parse_args()
    test_python_reference_read_contract_exact_cases()
    print("Python reference: 34 cases passed")
    if options.binary:
        verify_compiled_stdio(options.binary)
        print("Rust stdio: 34 cases passed")
