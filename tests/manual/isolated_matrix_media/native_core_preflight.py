"""Verify the installed production native package before fixture admission."""

import subprocess


def require_native_core(executable, checker):
    """Use the production isolated package check; never expose its output."""
    try:
        subprocess.run([str(executable), '-I', str(checker)], check=True,
                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL, timeout=30)
    except (OSError, subprocess.SubprocessError):
        raise RuntimeError('qa_native_core_unavailable') from None
