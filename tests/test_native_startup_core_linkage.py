"""Static source composition contract; no process, files outside checkout or DB."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
def source(relative):
    return (ROOT / relative).read_text()


class NativeStartupCoreLinkage(unittest.TestCase):
    def test_existing_read_store_and_native_use_one_core_path_selection(self):
        manifest = source("rust/userio-native-server/Cargo.toml")
        self.assertIn('userio-core = { path = "../userio-core" }', manifest)
        self.assertIn("pub mod read_startup_paths;", source("rust/userio-core/src/lib.rs"))
        self.assertIn("ReadStartupPaths::parse(", source("rust/userio-read-store/src/read_startup_config.rs"))
        self.assertIn("select_read_startup_paths(", source("rust/userio-read-store/src/read_process_startup.rs"))
        self.assertIn('userio-read-store = { path = "../userio-read-store" }', manifest)
        self.assertIn("read_current_process_startup()", source("rust/userio-native-server/src/read_store_startup.rs"))
        self.assertIn("pub use read_process_startup::{read_current_process_startup, ProcessSelectedReadStartup};", source("rust/userio-read-store/src/lib.rs"))
        main = source("rust/userio-native-server/src/main.rs")
        self.assertIn("BootstrapRuntime::from_process()", main)
        self.assertIn("runtime.route(request.method().as_str(), request.url())", main)

    def test_process_selection_has_no_open_or_readiness_authority(self):
        core = source("rust/userio-core/src/read_startup_paths.rs")
        self.assertEqual(set(re.findall(r'"USERIO_[A-Z_]+"', core)),
                         {'"USERIO_DB_PATH"', '"USERIO_RELEASE_FILE"'})
        for forbidden in ("std::fs", "Connection::open", "AdmittedOwner", "std::env::vars"):
            self.assertNotIn(forbidden, core)
        lib = source("rust/userio-native-server/src/lib.rs")
        self.assertIn("dependencies_unavailable", lib)
        self.assertNotIn("AdmittedOwner", lib)
        self.assertNotIn("open_read_only", lib)
        self.assertNotIn("status: 200", lib.split("fn unavailable_readiness", 1)[1]
                         .split("}", 1)[0])


if __name__ == "__main__":
    unittest.main()
