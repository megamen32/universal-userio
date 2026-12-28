"""Synthetic parser fixture; the real CLI/socket check runs only on hosted CI."""
import unittest
from pathlib import Path
import asterisk_console_fixture as f


class LoaderTrace(unittest.TestCase):
    def test_soname_mapping_requires_matching_absolute_initialization(self):
        root = Path("/fixture/libs")
        trace = ("12: file=libasteriskpj.so.2 [0]; generating link map\n"
                 "12: calling init: /fixture/libs/libasteriskpj.so.2\n"
                 "12: calling init: /fixture/libs/libc.so.6\n")
        self.assertEqual(f.loaded_libraries(trace, root), {"libasteriskpj.so.2", "libc.so.6"})
        for bad in (trace.replace("/fixture/libs/libasteriskpj.so.2", "/lib/libasteriskpj.so.2"),
                    trace.replace("12: calling init: /fixture/libs/libasteriskpj.so.2\n", "")):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                f.loaded_libraries(bad, root)

    def test_only_bundled_libraries_may_be_loaded(self):
        root = Path("/fixture/libs")
        good = ("  12: calling init: /fixture/libs/libc.so.6\n"
                "  12: file=/fixture/libs/libnss_files.so.2 [0]; generating link map\n"
                "  12: calling fini: /fixture/libs/libc.so.6 [0]\n")
        self.assertEqual(f.loaded_libraries(good, root), {"libc.so.6", "libnss_files.so.2"})
        for bad in (good.replace("/fixture/libs/libnss_files.so.2", "/lib/x86_64-linux-gnu/libnss_files.so.2"),
                    good.replace("calling init: /fixture/libs/libc.so.6", "calling init: /fixture/libs/../libc.so.6"),
                    good.replace("calling init: /fixture/libs/libc.so.6", "calling init: libc.so.6"),
                    "", "12: calling init: /fixture/libs/libfixture.so.1\n"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                f.loaded_libraries(bad, root)


if __name__ == "__main__":
    unittest.main()
