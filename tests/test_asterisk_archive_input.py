"""Pure synthetic archive/lock fixtures. No download or execution."""
import io
import lzma
import tarfile
import unittest

import asterisk_archive_input as a


def elf(tail=b""):
    return bytes.fromhex("7f454c460201") + bytes(12) + bytes.fromhex("3e00") + tail


def archive(entries):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w") as tar:
        for name, kind, value in entries:
            member = tarfile.TarInfo(name)
            if kind == "file":
                member.size = len(value)
                tar.addfile(member, io.BytesIO(value))
            else:
                member.type = tarfile.SYMTYPE if kind == "symlink" else tarfile.LNKTYPE
                member.linkname = value
                tar.addfile(member)
    return stream.getvalue()


class InputTest(unittest.TestCase):
    def build(self, entries):
        regular, links = {}, {}
        a.extract_members(archive(entries), regular, links)
        return a.materialize(regular, links)

    def test_release_signature_requires_pinned_debian_signer(self):
        # The 2022 InRelease has two signatures. The Buster signing key was
        # removed from the current distro keyring; Bullseye remains trusted.
        good = ("[GNUPG:] GOODSIG 0E98404D386FA1D9 Debian Archive\n"
                "[GNUPG:] VALIDSIG A7236886F3CCCAAD148A27F80E98404D386FA1D9 2022-02-12 1644697396 0 4 0 1 10 01 1F89983E0081FDE018F3CC9673A4F27B8DD47936\n")
        retired = ("[GNUPG:] NEWSIG\n"
                   "[GNUPG:] ERRSIG 648ACFD622F3D138 1 10 01 1644697393 9 0146DC6D4A0B2914BDED34DB648ACFD622F3D138\n"
                   "[GNUPG:] NO_PUBKEY 648ACFD622F3D138\n")
        self.assertIsNone(a.verify_release_status(2, retired + "[GNUPG:] NEWSIG\n" + good))
        self.assertIsNone(a.verify_release_status(0, good))
        for code, output in (
            (2, retired), (2, good), (0, ""),
            (2, retired.replace("648ACFD622F3D138", "1234567890123456") + good),
            (2, retired.replace(" 9 ", " 4 ") + good),
            (0, good.replace("A7236886F3CCCAAD148A27F80E98404D386FA1D9", "0" * 40)),
            (0, good.replace("1F89983E0081FDE018F3CC9673A4F27B8DD47936", "0" * 40)),
            (2, retired + good + "[GNUPG:] BADSIG 1234567890123456 Unknown\n"),
            (0, good.replace("GOODSIG", "REVKEYSIG")),
            (0, good.replace("GOODSIG", "EXPKEYSIG")),
            (0, good + "[GNUPG:] NODATA 1\n"),
        ):
            with self.subTest(code=code, output=output), self.assertRaises(ValueError):
                a.verify_release_status(code, output)

    def test_exact_loader_and_aliases(self):
        files = self.build([
            ("./usr/sbin/asterisk", "file", elf(b"binary")),
            ("./lib/x86_64-linux-gnu/ld-2.33.so", "file", elf(b"loader")),
            ("./lib64/ld-linux-x86-64.so.2", "symlink", "/lib/x86_64-linux-gnu/ld-2.33.so"),
            ("./usr/lib/x86_64-linux-gnu/libfixture.so.1", "file", elf(b"library")),
            ("./usr/lib/x86_64-linux-gnu/libfixture.so", "symlink", "libfixture.so.1"),
            ("./usr/share/doc/asterisk/copyright", "file", b"unrelated"),
        ])
        self.assertEqual(files[a.PREFIX + "asterisk"], elf(b"binary"))
        self.assertEqual(files[a.PREFIX + "asterisk-libs/" + a.LOADER], elf(b"loader"))
        self.assertEqual(files[a.PREFIX + "asterisk-libs/libfixture.so"], elf(b"library"))
        self.assertEqual(len(files), 5)

    def test_missing_loader_and_wrong_architecture(self):
        with self.assertRaisesRegex(ValueError, "loader"):
            self.build([(a.BINARY, "file", elf())])
        with self.assertRaisesRegex(ValueError, "non-amd64"):
            self.build([(a.BINARY, "file", b"wrong")])

    def test_no_external_file_or_alias_cycle(self):
        with self.assertRaisesRegex(ValueError, "unsafe"):
            self.build([("../outside", "file", b"outside")])
        with self.assertRaisesRegex(ValueError, "cyclic"):
            self.build([(a.BINARY, "file", elf()),
                        ("lib64/" + a.LOADER, "symlink", a.LOADER)])
        with self.assertRaisesRegex(ValueError, "missing"):
            self.build([(a.BINARY, "file", elf()),
                        ("lib64/" + a.LOADER, "symlink", "/outside/loader.so")])

    def test_conflicting_library_basename(self):
        with self.assertRaisesRegex(ValueError, "conflicting"):
            self.build([(a.BINARY, "file", elf()),
                        ("lib64/" + a.LOADER, "file", elf(b"loader")),
                        ("lib/x86_64-linux-gnu/libx.so", "file", elf(b"first")),
                        ("usr/lib/x86_64-linux-gnu/libx.so", "file", elf(b"second"))])

    def test_loader_resolution_rejects_host_fallback(self):
        root = "/fixture/locked"
        report = ("linux-vdso.so.1 (0x1234)\n"
                  "libc.so.6 => /fixture/locked/libc.so.6 (0x1234)\n"
                  "/fixture/locked/ld-linux-x86-64.so.2 (0x1234)\n")
        self.assertEqual(a.check_resolution(report, root), [a.LOADER, "libc.so.6"])
        for bad in (report.replace("/fixture/locked/libc.so.6", "/lib/libc.so.6"),
                    report.replace("libc.so.6 => /fixture/locked/libc.so.6 (0x1234)", "libc.so.6 => not found"),
                    "linux-vdso.so.1 (0x1234)"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                a.check_resolution(bad, root)

    def test_lock_membership_and_exact_digest(self):
        row = {"Package":"asterisk", "Version":"1:fixture", "Architecture":"amd64",
               "Filename":"pool/main/a/asterisk/fixture.deb", "Size":"4", "SHA256":a.sha(b"test")}
        raw = "\n".join(f"{key}: {value}" for key, value in row.items()).encode() + b"\n"
        index = a.package_index(lzma.compress(raw))
        record = dict(row, Source="asterisk (1:fixture)")
        self.assertEqual(a.checked_package(record, index), row)
        for key in ("Version", "SHA256", "Source", "Architecture"):
            with self.subTest(key=key), self.assertRaises(ValueError):
                a.checked_package(dict(record, **{key: "wrong"}), index)
        self.assertEqual(a.verified(b"test", row["SHA256"], 4), b"test")
        with self.assertRaises(ValueError): a.verified(b"tamper", row["SHA256"], 4)


if __name__ == "__main__":
    unittest.main()
