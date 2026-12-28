#!/usr/bin/env python3
"""Fail-closed check for the private GHCR image package."""

import json
import os
import sys
import time
import urllib.error
import urllib.request


def main(phase):
    token = os.environ.get("GH_TOKEN")
    if not token:
        raise SystemExit("GITHUB_TOKEN is required; refusing to proceed.")
    url = "https://api.github.com/users/megamen32/packages/container/universal-userio-voice"
    request = urllib.request.Request(url, headers={
        "Authorization": "Bearer " + token,
        "Accept": "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28",
    })
    for attempt in range(5 if phase == "after" else 1):
        try:
            with urllib.request.urlopen(request, timeout=30) as response:
                package = json.load(response)
        except urllib.error.HTTPError as exc:
            if exc.code == 404 and phase == "after" and attempt < 4:
                time.sleep(3)
                continue
            if exc.code == 404:
                raise SystemExit(
                    "Package metadata returned HTTP 404: the package may be missing, "
                    "or this workflow token may not have access. The private package "
                    "must exist and grant this repository's Actions access; refusing "
                    "to proceed."
                )
            raise SystemExit(f"Package visibility check failed (HTTP {exc.code}); refusing to proceed.")
        except (OSError, ValueError):
            raise SystemExit("Package visibility could not be verified; refusing to proceed.")
        if package.get("visibility") != "private":
            raise SystemExit("Package is not private; refusing to proceed. No visibility change attempted.")
        print("Package visibility verified: private.")
        return


if __name__ == "__main__":
    main(sys.argv[1])
