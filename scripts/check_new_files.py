#!/usr/bin/env python3
"""Check added Git blobs from a GitHub pull request or push event."""
import ast
import json
import os
import subprocess
import sys


def git(*args, input=None):
    return subprocess.check_output(['git', *args], input=input)


def annotation(level, path, message):
    # GitHub annotation properties and messages have different escaping rules.
    escape = lambda value: value.replace('%', '%25').replace('\r', '%0D').replace('\n', '%0A')
    print(f'::{level} file={escape(path).replace(",", "%2C").replace(":", "%3A")}::{escape(message)}')


def main():
    with open(os.environ['GITHUB_EVENT_PATH'], encoding='utf-8') as event_file:
        event = json.load(event_file)
    if 'pull_request' in event:
        pr = event['pull_request']
        head = pr['head']['sha']
        base = git('merge-base', pr['base']['sha'], head).decode().strip()
    else:
        head = event['after']
        base = event['before']
        if set(base) == {'0'}:
            base = git('hash-object', '-t', 'tree', '--stdin', input=b'').decode().strip()

    names = git('diff', '--find-renames=100%', '--diff-filter=A', '--name-only', '-z', base, head).split(b'\0')
    failed = False
    for name in filter(None, names):
        path = os.fsdecode(name)
        if git('cat-file', '-t', f'{head}:{path}').strip() != b'blob':
            continue
        content = git('show', f'{head}:{path}')
        if b'\0' in content:
            continue
        lines = content.count(b'\n') + bool(content and not content.endswith(b'\n'))
        if lines > 600:
            annotation('error', path, f'{path}: {lines} lines; maximum is 600. Split this file.')
            failed = True
        elif lines > 400:
            annotation('warning', path, f'{path}: {lines} lines; consider splitting this file (soft limit 400).')
        if path.endswith('.py'):
            try:
                tree = ast.parse(content)
            except (SyntaxError, ValueError, UnicodeDecodeError):
                continue
            for function in (node for node in ast.walk(tree) if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef))):
                branches = sum(isinstance(node, (ast.If, ast.For, ast.AsyncFor, ast.While, ast.Try, ast.Match)) for node in ast.walk(function))
                if branches > 15:
                    annotation('warning', path, f'{path}:{function.lineno}: {function.name} has {branches} branches; consider simplifying (complexity advisory).')
    return int(failed)


if __name__ == '__main__':
    sys.exit(main())
