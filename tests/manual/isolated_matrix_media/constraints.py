"""Turn the exact deployed requirements into pip-legal QA constraints.

Extras request additional packages when installing a requirement; a constraint
only limits a named package's version. Strip extras from the constraint
projection, not from the actual requirements, preserving all exact pins and
environment marker semantics.
"""
from pathlib import Path
import sys

try:
    from packaging.requirements import Requirement, InvalidRequirement
    from packaging.version import Version, InvalidVersion
except ImportError:
    # The base image already has pip; no bootstrap dependency/network needed.
    from pip._vendor.packaging.requirements import Requirement, InvalidRequirement
    from pip._vendor.packaging.version import Version, InvalidVersion


def normalize(text):
    lines = []
    for raw in text.splitlines():
        value = raw.strip()
        if not value or value.startswith('#'):
            continue
        try:
            requirement = Requirement(value)
            specs = list(requirement.specifier)
            if requirement.url is not None or len(specs) != 1 or specs[0].operator != '==':
                raise ValueError('exact pinned requirement required')
            version = specs[0].version
            Version(version)  # Reject wildcard and non-version constraints.
        except (InvalidRequirement, InvalidVersion):
            raise ValueError('invalid exact pinned requirement') from None
        marker = f'; {requirement.marker}' if requirement.marker is not None else ''
        lines.append(f'{requirement.name}=={version}{marker}')
    if not lines:
        raise ValueError('empty constraints projection')
    return '\n'.join(lines) + '\n'


if __name__ == '__main__':
    source, target = map(Path, sys.argv[1:])
    target.write_text(normalize(source.read_text()))
