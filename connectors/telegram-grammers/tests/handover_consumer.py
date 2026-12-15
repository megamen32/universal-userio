"""External, offline read-through-adapter handover and rollback regression."""
import json
import os
import subprocess
import tempfile

from universal_userio.connector_contract import ConnectorRegistry, HttpConnector


def main():
    with tempfile.TemporaryDirectory(prefix="handover-") as directory:
        process = subprocess.Popen(
            [os.environ["USERIO_HANDOVER_FIXTURE"], directory],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
        )
        try:
            info = json.loads(process.stdout.readline())
            registry = ConnectorRegistry({("synthetic", "telegram:123"): [
                HttpConnector(info["url"], token="synthetic")
            ]})

            def read():
                return registry.execute("synthetic", "telegram:123", "channels.read", {"message_id": "fixture"})["text"]

            def transition(command):
                process.stdin.write(command + "\n")
                process.stdin.flush()
                return json.loads(process.stdout.readline())

            assert read() == "old"
            assert transition("contended")["outcome"] == "incumbent-retained"
            assert read() == "old"
            assert transition("success")["outcome"] == "candidate"
            assert read() == "candidate"
            assert transition("restore-old")["outcome"] == "old"
            assert read() == "old"
            result = transition("fail-candidate")
            try:
                actual = read()
            except Exception as error:
                actual = type(error).__name__ + ":" + str(error)
            print("candidate failure:", result["outcome"], "external read:", actual, flush=True)
            assert result["outcome"] == "rolled-back" and actual == "old"
            assert transition("contended")["outcome"] == "incumbent-retained"
            assert read() == "old"
            assert transition("evidence") == {"orderly_releases": 3}
            print("adapter reads: old -> candidate -> old -> old; contention retained old")
        finally:
            process.stdin.close()
            process.wait(timeout=10)


if __name__ == "__main__":
    main()
