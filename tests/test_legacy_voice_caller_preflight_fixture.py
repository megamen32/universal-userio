"""Synthetic legacy Voice caller preflight; not a production release gate.

This fixture exercises the private caller contract with inert tar members and
an injected build/push sentinel. It must not read private artifacts, fetch
dependencies, invoke Docker, or make a public workflow accept private inputs.
"""
import io
import tarfile
import unittest
from pathlib import PurePosixPath
from unittest.mock import Mock


PREFIX = "deploy/containers/external/"
LEGACY_REQUIRED = frozenset({
    "deploy/containers/release.json",
    PREFIX + "userio_hermes_dispatcher.py",
    PREFIX + "himalaya",
    PREFIX + "himalaya-licenses/LICENSE-APACHE",
    PREFIX + "himalaya-licenses/LICENSE-MIT",
    PREFIX + "asterisk",
    PREFIX + "asterisk-libs/ld-linux-x86-64.so.2",
})
ADAPTER = PREFIX + "agentcall_secretary_voice.py"
LIB_PREFIX = PREFIX + "asterisk-libs/"
PRIVATE_INPUTS = frozenset({PREFIX + "userio_hermes_dispatcher.py", ADAPTER})


def _fixture_archive(names):
    result = io.BytesIO()
    with tarfile.open(fileobj=result, mode="w") as archive:
        for index, name in enumerate(names):
            # Inert, fabricated bytes: no producer files or package bytes.
            payload = f"synthetic member {index}\n".encode()
            member = tarfile.TarInfo(name)
            member.size = len(payload)
            archive.addfile(member, io.BytesIO(payload))
    result.seek(0)
    return result


def _safe_regular_names(stream):
    names = set()
    observed = set()
    with tarfile.open(fileobj=stream, mode="r:*") as archive:
        for member in archive:
            path = PurePosixPath(member.name)
            if path.is_absolute() or ".." in path.parts:
                raise RuntimeError("unsafe archive member")
            if member.name in observed:
                raise RuntimeError("duplicate archive member")
            observed.add(member.name)
            if member.isdir():
                continue
            if not member.isfile():
                raise RuntimeError("nonregular archive member")
            names.add(member.name)
    return names


def fixture_legacy_private_caller(stream, *, context_mode, receipts_checked, build_push):
    """Model the preflight boundary, not the actual image or artifact verifier.

    receipts_checked is exclusively a synthetic assertion in this fixture.
    A real caller must independently verify inputs using the existing helpers.
    """
    names = _safe_regular_names(stream)
    if context_mode == "public-git-archive":
        if names & PRIVATE_INPUTS:
            raise RuntimeError("private input found in public source; stop")
        raise RuntimeError("source-only public archive cannot build legacy voice; stop")
    if context_mode != "private-dispatcher-context":
        raise RuntimeError("explicit legacy private context required")
    if ADAPTER in names:
        raise RuntimeError("portable adapter belongs to portable-voice, not legacy voice")
    missing = LEGACY_REQUIRED - names
    # The lock/receipt helper verifies the full real loader closure; this is
    # only a fixture sanity check that a library member beyond the loader exists.
    if not any(n.startswith(LIB_PREFIX) and ".so" in n and
               n != LIB_PREFIX + "ld-linux-x86-64.so.2" for n in names):
        missing = missing | {LIB_PREFIX + "<verified closure>"}
    if missing:
        raise RuntimeError("missing explicit legacy context members: " + ", ".join(sorted(missing)))
    if not receipts_checked:
        raise RuntimeError("independent dispatcher/Asterisk verification required")
    # Injected sentinel only. Production is never invoked by this fixture.
    return build_push(target="voice", context_mode=context_mode)


class LegacyPrivateCallerPreflightFixture(unittest.TestCase):
    def setUp(self):
        self.builder = Mock(name="inert_build_push_sentinel")
        self.builder.return_value = "fixture-only"
        self.complete = sorted(LEGACY_REQUIRED | {LIB_PREFIX + "libsynthetic.so.1"})

    def test_raw_public_git_archive_stops_before_both_build_and_push(self):
        with self.assertRaisesRegex(RuntimeError, "source-only public archive"):
            fixture_legacy_private_caller(
                _fixture_archive(["Dockerfile", "src/universal_userio/service.py"]),
                context_mode="public-git-archive",
                receipts_checked=False, build_push=self.builder,
            )
        self.builder.assert_not_called()

    def test_public_archive_containing_dispatcher_is_held_even_if_members_are_complete(self):
        with self.assertRaisesRegex(RuntimeError, "private input found"):
            fixture_legacy_private_caller(
                _fixture_archive(self.complete), context_mode="public-git-archive",
                receipts_checked=True, build_push=self.builder,
            )
        self.builder.assert_not_called()

    def test_each_missing_explicit_input_or_library_closure_is_rejected(self):
        for missing in self.complete:
            with self.subTest(missing=missing):
                with self.assertRaisesRegex(RuntimeError, "missing explicit"):
                    fixture_legacy_private_caller(
                        _fixture_archive([n for n in self.complete if n != missing]),
                        context_mode="private-dispatcher-context",
                        receipts_checked=True, build_push=self.builder,
                    )
        self.builder.assert_not_called()

    def test_wrong_mode_unverified_receipts_or_portable_adapter_fail_closed(self):
        for names, mode, verified, message in (
            (self.complete, "portable-voice", True, "explicit legacy"),
            (self.complete, "private-dispatcher-context", False, "independent"),
            (self.complete + [ADAPTER], "private-dispatcher-context", True, "portable adapter"),
        ):
            with self.subTest(mode=mode, verified=verified):
                with self.assertRaisesRegex(RuntimeError, message):
                    fixture_legacy_private_caller(
                        _fixture_archive(names), context_mode=mode,
                        receipts_checked=verified, build_push=self.builder,
                    )
        self.builder.assert_not_called()

    def test_unsafe_duplicate_or_nonregular_archive_fails_before_sentinel(self):
        for names in (["../escape"], ["/absolute"], self.complete + [self.complete[0]]):
            with self.assertRaisesRegex(RuntimeError, "unsafe|duplicate"):
                fixture_legacy_private_caller(
                    _fixture_archive(names), context_mode="private-dispatcher-context",
                    receipts_checked=True, build_push=self.builder,
                )
        archive = io.BytesIO()
        with tarfile.open(fileobj=archive, mode="w") as tar:
            info = tarfile.TarInfo(PREFIX + "userio_hermes_dispatcher.py")
            info.type = tarfile.SYMTYPE
            info.linkname = "/outside"
            tar.addfile(info)
        archive.seek(0)
        with self.assertRaisesRegex(RuntimeError, "nonregular"):
            fixture_legacy_private_caller(
                archive, context_mode="private-dispatcher-context",
                receipts_checked=True, build_push=self.builder,
            )
        self.builder.assert_not_called()

    def test_complete_verified_synthetic_private_plan_reaches_only_inert_target(self):
        value = fixture_legacy_private_caller(
            _fixture_archive(self.complete), context_mode="private-dispatcher-context",
            receipts_checked=True, build_push=self.builder,
        )
        self.assertEqual(value, "fixture-only")
        self.builder.assert_called_once_with(target="voice", context_mode="private-dispatcher-context")


if __name__ == "__main__":
    unittest.main()
