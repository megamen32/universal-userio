"""Source-only legacy backend manifest and exact private descriptor boundary."""
import ast
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "rust/userio-native-server/src"

def test_fixed_generated_legacy_topology():
    tree = ast.parse((ROOT / "scripts/container_release.py").read_text())
    workers = next(ast.literal_eval(n.value) for n in tree.body if isinstance(n, ast.Assign) and any(isinstance(t, ast.Name) and t.id == "WORKERS" for t in n.targets))
    expected = {name: args for name, args in workers.values()}
    expected["telemost"] = ["python", "-m", "universal_userio.telemost.worker"]
    source = (NATIVE / "backend_process_topology.rs").read_text()
    actual = {}
    for name, args in re.findall(r'\(\s*"([^"]+)",\s*&\[(.*?)\],\s*Role::\w+,?\s*\)', source, re.S):
        actual[name] = re.findall(r'"([^"]+)"', args)
    assert actual == expected
    assert "RetainedEnvironment" in source and "environment.insert(key, value)" in source
    assert re.search(r"Ok\(BackendTopology\s*\{\s*roles,\s*workers,?\s*\}\)", source)
    assert not re.search(r"Ok\(BackendTopology\s*\{[^}]*environments", source)
    assert 'map_err(|_| ())' in source

def test_fixed_metadata_custody_has_no_content_or_launch_effect():
    source = (NATIVE / "backend_process_config_custody.rs").read_text()
    assert 'c"/"' in source and 'c"etc"' in source and 'c"userio-containers"' in source and 'c"processes.json"' in source
    shared = (NATIVE / "protected_descriptor_primitives.rs").read_text()
    assert '#[path = "protected_descriptor_primitives.rs"]' in source
    assert "libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC" in shared
    assert not any(token in shared for token in ("read_to_string(", "Command::", "O_RDWR", "O_CREAT |", "/proc/self/fd"))
    assert "m.uid() == uid" in source and "m.gid() == gid" in source and "mode == 0o600" in source
    assert "m.nlink() == 1" in source and "uid == 0" in source
    assert "symlink_metadata" in source and re.search(r"descriptor\s*\.metadata\(\)", source) and "custody.recheck()?" in source
    assert not any(token in source for token in ("read_to_string(", "Command::", "O_RDWR", "O_CREAT |", "/proc/self/fd"))
    main = (NATIVE / "main.rs").read_text()
    assert "select_current_process_backend_config_metadata" not in main
    assert "select_current_process_backend_manifest" not in main
    assert "select_current_process_telegram_spec" not in main
    assert "select_current_process_backend_role_specs" not in main
    assert "select_current_process_unstarted_backend_supervisor" not in main
    assert "WorkerSupervisor::<crate::owned_child::OwnedChild>::new(" in source
    assert re.search(r"self\s*\.specs\s*\.slot_names\(\)", source) and '"core"' in source
    assert ".register(" not in source and "reserve_initial(" not in source
    assert "PrivateRoleSpec::Unported" in (NATIVE / "backend_process_topology.rs").read_text()
    assert "libc::getgroups" in source and "libc::getuid()" in source
    topology = (NATIVE / "backend_process_topology.rs").read_text()
    assert "TelegramProcessSpec::from_existing_process(&exact_row)" in topology
    assert "selected_groups != actual_groups" in topology
    assert ".spawn(" not in source + topology
    assert "take(MAX_MANIFEST_BYTES + 1)" in source
    assert source.count("self.check_read_leaf(&file)?") == 3
    assert "parent.as_raw_fd()" in source and "COMPONENTS[2].as_ptr()" in source
    assert "parse_legacy_backend_topology" not in main
