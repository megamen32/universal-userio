import os
import subprocess

result = subprocess.run(
    ["cargo", "test", "--locked", "--offline", "--lib", "candidate::tests::offline_enrollment_fixture", "--", "--exact", "--nocapture"],
    check=True, capture_output=True, text=True, env=os.environ,
)
assert "running 1 test\n" in result.stdout, result.stdout
assert "reopened account: 123\n" in result.stdout, result.stdout
assert "confirmed sessions: 1; refusal bytes unchanged: true\n" in result.stdout, result.stdout
assert "successful publication effects: 2; refusal delta: 0; replay effects: 1\n" in result.stdout, result.stdout
print("PASS: disposable challenge verified, published and reopened for the expected account")
