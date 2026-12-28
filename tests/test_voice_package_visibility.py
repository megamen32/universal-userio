import io
import sys
import urllib.error
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from scripts import check_voice_package_visibility as check


def test_404_explains_missing_or_inaccessible_package(monkeypatch):
    monkeypatch.setenv("GH_TOKEN", "test-token")
    monkeypatch.setattr(
        check.urllib.request,
        "urlopen",
        lambda *_args, **_kwargs: (_ for _ in ()).throw(
            urllib.error.HTTPError("https://api.github.com", 404, "not found", {}, io.BytesIO())
        ),
    )

    with pytest.raises(SystemExit, match="may be missing.*may not have access"):
        check.main("before")


def test_non_private_package_is_rejected(monkeypatch):
    monkeypatch.setenv("GH_TOKEN", "test-token")

    class Response:
        def __enter__(self):
            return self

        def __exit__(self, *_args):
            return False

        def read(self):
            return b'{"visibility":"public"}'

    monkeypatch.setattr(check.urllib.request, "urlopen", lambda *_args, **_kwargs: Response())

    with pytest.raises(SystemExit, match="Package is not private"):
        check.main("before")
