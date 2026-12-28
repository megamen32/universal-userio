"""Pure shadow-mode selection from explicit changed-path records.

CLI reads a JSON array from stdin and emits an explanation. Nothing here runs
tests, modifies CI, or treats a selected result as sufficient for merging.
Python 3.11+ (stdlib tomllib).
"""
from __future__ import annotations

import argparse
import ast
from importlib.util import resolve_name
import json
from pathlib import Path
import re
import sys
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]


def read_manifest(path):
    with open(path, 'rb') as file:
        return tomllib.load(file)


def _path(value):
    return (isinstance(value, str) and value and '\x00' not in value
            and '\\' not in value
            and not value.startswith('/')
            and all(part not in {'', '.', '..'} for part in value.split('/')))


def _matches(path, rule):
    if rule.endswith('/**'):
        return path.startswith(rule[:-2])
    return path == rule


def _validate(manifest):
    if set(manifest) != {'version', 'policy_tests', 'docs_only', 'full_paths', 'modules'}:
        raise ValueError('invalid_manifest_fields')
    if manifest['version'] != 1 or not isinstance(manifest['modules'], dict) or not manifest['modules']:
        raise ValueError('invalid_manifest_version_or_modules')
    def strings(value, *, empty=True):
        if not isinstance(value, list) or (not empty and not value):
            raise ValueError('invalid_manifest_list')
        if not all(_path(x) for x in value) or len(value) != len(set(value)):
            raise ValueError('invalid_or_duplicate_manifest_paths')
    for key in ('policy_tests', 'docs_only', 'full_paths'):
        strings(manifest[key], empty=False)
    if any('*' in x for x in manifest['docs_only'] + manifest['policy_tests']):
        raise ValueError('docs_and_policy_must_be_exact')
    for name, module in manifest['modules'].items():
        if not isinstance(name, str) or not re.fullmatch(r'[a-z][a-z0-9_]*', name):
            raise ValueError('invalid_module_id')
        if not isinstance(module, dict) or set(module) != {'sources','tests','boundary','depends_on'}:
            raise ValueError('invalid_module_definition')
        for key in ('sources','tests','boundary','depends_on'):
            strings(module[key], empty=key in {'boundary','depends_on'})
        if any('*' in x for x in module['tests'] + module['boundary']):
            raise ValueError('test_paths_must_be_exact')
        if any(dep not in manifest['modules'] or dep == name for dep in module['depends_on']):
            raise ValueError('unknown_or_self_dependency')
    for rule in manifest['full_paths'] + [
        pattern for module in manifest['modules'].values() for pattern in module['sources']
    ]:
        if '*' in rule and (not rule.endswith('/**') or '*' in rule[:-3]):
            raise ValueError('only_exact_or_tree_paths_supported')


def _classify(manifest, path):
    if any(_matches(path, rule) for rule in manifest['full_paths']):
        return {'mode':'full','modules':[],'reason':'shared_or_policy_path'}
    modules = sorted(name for name,module in manifest['modules'].items()
                     if any(_matches(path,rule) for rule in module['sources'] + module['tests'] + module['boundary']))
    if modules:
        return {'mode':'selected','modules':modules,'reason':'explicit_module_owner'}
    if path in manifest['docs_only']:
        return {'mode':'docs_only','modules':[],'reason':'explicit_non_runtime_doc'}
    return {'mode':'full','modules':[],'reason':'unmapped_path'}


def inventory(manifest, paths):
    """Every supplied path is explicitly classified, including fail-closed full."""
    _validate(manifest)
    return {path:_classify(manifest,path) if _path(path) else
            {'mode':'full','modules':[],'reason':'malformed_path'} for path in sorted(set(paths))}


def missing_test_paths(manifest, root):
    """Audit only concrete cases named by the manifest, not test collection."""
    _validate(manifest)
    paths=set(manifest['policy_tests'])
    for module in manifest['modules'].values():
        paths.update(module['tests'] + module['boundary'])
    return sorted(path for path in paths if not (Path(root)/path).is_file())


def _changed_paths(change):
    if not isinstance(change, dict):
        raise ValueError('malformed_diff_record')
    status=change.get('status')
    if not isinstance(status,str):
        raise ValueError('missing_status')
    if re.fullmatch(r'[RC](?:[0-9]{1,3})?',status):
        if len(status)>1 and int(status[1:])>100:
            raise ValueError('invalid_similarity_score')
        if set(change) != {'status','old_path','new_path'}:
            raise ValueError('rename_or_copy_requires_both_paths')
        paths=[change['old_path'],change['new_path']]
    elif status in {'A','M','D','T'} and set(change) == {'status','path'}:
        paths=[change['path']]
    else:
        raise ValueError('unsupported_diff_record')
    if not all(_path(path) for path in paths):
        raise ValueError('malformed_changed_path')
    return paths


def _closure(manifest, selected):
    # A module depending on an affected module is also affected, transitively.
    result=set(selected)
    while True:
        added={name for name,module in manifest['modules'].items()
               if result.intersection(module['depends_on'])}
        if added <= result:
            return sorted(result)
        result.update(added)


def _result(mode, *, modules=(), tests=(), reasons=(), deleted_tests=()):
    return {'mode':mode, 'modules':sorted(set(modules)), 'tests':sorted(set(tests)),
            'reasons':list(reasons), 'deleted_tests':sorted(set(deleted_tests)),
            'shadow_only':True, 'requires_full_suite':mode=='full'}


def select(manifest, changes):
    """Select exact affected module closure; unknown/malformed changes force full."""
    try:
        _validate(manifest)
        if not isinstance(changes,(list,tuple)) or not changes:
            return _result('full', reasons=[{'reason':'empty_or_missing_diff'}])
        reasons=[]
        selected=set()
        deleted_tests=set()
        broad=False
        for change in changes:
            paths=_changed_paths(change)
            for path in paths:
                choice=_classify(manifest,path)
                reasons.append({'path':path, **choice})
                broad |= choice['mode']=='full' or change['status']=='T'
                selected.update(choice['modules'])
                if (change['status']=='D' or
                    change['status'].startswith('R') and path==change['old_path']):
                    if path in manifest['policy_tests'] or any(
                        path in m['tests']+m['boundary'] for m in manifest['modules'].values()
                    ):
                        deleted_tests.add(path)
                        if change['status']=='D' or path!=change['new_path']:
                            broad=True
        if deleted_tests:
            reasons.append({'reason':'test_removed_or_renamed_requires_full_review',
                            'paths':sorted(deleted_tests)})
        if broad:
            return _result('full',modules=selected,tests=manifest['policy_tests'],
                           reasons=reasons,deleted_tests=deleted_tests)
        modules=_closure(manifest,selected)
        tests=set(manifest['policy_tests'])
        for name in modules:
            module=manifest['modules'][name]
            tests.update(module['tests']+module['boundary'])
            if name not in selected:
                reasons.append({'module':name,'reason':'reverse_transitive_dependency'})
        return _result('selected' if modules else 'docs_only',
                       modules=modules, tests=tests, reasons=reasons)
    except (KeyError,TypeError,ValueError) as exc:
        return _result('full',reasons=[{'reason':'invalid_manifest_or_diff','detail':str(exc)}])



def _python_import_graph(files):
    """Conservative static evidence: no imports or test modules executed."""
    aliases={}
    modules={}
    for path in files:
        if not _path(path) or not path.endswith('.py'):
            raise ValueError('invalid_python_evidence_path')
        parts=path[:-3].split('/')
        if parts[0]=='src':
            parts=parts[1:]
        is_package=parts[-1]=='__init__'
        if is_package:
            parts=parts[:-1]
        module='.'.join(parts)
        modules[path]=(module,module if is_package else module.rpartition('.')[0])
        names={module}
        # tests import test fixtures by bare name; voice scripts may be flat.
        if path.startswith(('tests/','src/universal_userio/voice/')) and not is_package:
            names.add(parts[-1])
        for name in names:
            aliases.setdefault(name,set()).add(path)
    reverse={}
    uncertain=set()
    for path,source in files.items():
        try:
            tree=ast.parse(source)
        except (SyntaxError,TypeError):
            raise ValueError('python_import_parse_failed:'+path) from None
        names=set()
        _,package=modules[path]
        for node in ast.walk(tree):
            if isinstance(node,ast.Import):
                names.update(item.name for item in node.names)
            elif isinstance(node,ast.ImportFrom):
                name=node.module or ''
                if node.level:
                    try:
                        name=resolve_name('.'*node.level+name,package)
                    except (ImportError,ValueError):
                        uncertain.add(path)
                        continue
                names.add(name)
                names.update(name+'.'+item.name for item in node.names)
            elif isinstance(node,ast.Call):
                fn=node.func
                name=fn.id if isinstance(fn,ast.Name) else fn.attr if isinstance(fn,ast.Attribute) else ''
                if name in {'import_module','__import__','spec_from_file_location','load_module'}:
                    if (name in {'import_module','__import__'} and node.args
                            and isinstance(node.args[0],ast.Constant)
                            and isinstance(node.args[0].value,str)
                            and not node.args[0].value.startswith('.')):
                        names.add(node.args[0].value)
                    else:
                        uncertain.add(path)
        for name in names:
            targets=aliases.get(name,set())
            if len(targets)>1:
                uncertain.add(path)
            for target in targets-{path}:
                reverse.setdefault(target,set()).add(path)
    return reverse,uncertain


def audit_python_imports(manifest, changes, files, *, selection=None, roots=None):
    """Check observed direct/fixture import closure against candidate selection.

    This is a lower-bound audit of supplied Python source texts. A caller must
    separately prove completeness of the snapshot and both graph revisions;
    it is not a release gate or proof of all dynamic runtime dependencies.
    """
    result=select(manifest,changes) if selection is None else selection
    if result['requires_full_suite'] or result['mode']=='docs_only':
        return result
    try:
        reverse,uncertain=_python_import_graph(files)
        changed={path for record in changes for path in _changed_paths(record)} if roots is None else set(roots)
        if any(not p.endswith('.py') or p not in files for p in changed):
            raise ValueError('changed_path_missing_or_non_python_evidence')
        todo=list(changed)
        seen=set()
        missing=set()
        unknown=set()
        relevant_uncertain=set()
        while todo:
            path=todo.pop()
            if path in seen:
                continue
            seen.add(path)
            if path in uncertain:
                relevant_uncertain.add(path)
            reverse_paths=reverse.get(path,set())
            # Shared source importers are explicit boundary stops: read their
            # direct tests, but do not turn every transitively imported core
            # service into an unrelated provider test. Changes to the shared
            # source itself always select full. Unknown source importers are
            # a gap, not a reviewed stop.
            shared=path not in changed and path.startswith('src/') and (
                _classify(manifest,path)['reason']=='shared_or_policy_path')
            if path not in changed and path.startswith('src/') and (
                    _classify(manifest,path)['reason']=='unmapped_path'):
                unknown.add(path)
            if path.startswith('tests/') and path not in result['tests']:
                missing.add(path)
            todo.extend(p for p in reverse_paths if not shared or p.startswith('tests/'))
        extra=[]
        if missing:
            extra.append({'reason':'observed_test_importer_not_selected','paths':sorted(missing)})
        if unknown:
            extra.append({'reason':'observed_source_importer_unmapped','paths':sorted(unknown)})
        if relevant_uncertain:
            extra.append({'reason':'uncertain_dynamic_import','paths':sorted(relevant_uncertain)})
        if extra:
            return _result('full',modules=result['modules'],tests=manifest['policy_tests'],
                           reasons=result['reasons']+extra)
        return {**result,'import_audit':{'paths_examined':len(files),'relevant_paths':len(seen),
                                       'coverage':'observed_python_imports_only'}}
    except (KeyError,TypeError,ValueError) as exc:
        return _result('full',reasons=result['reasons']+[
            {'reason':'python_import_evidence_unavailable','detail':str(exc)}])


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--manifest',type=Path,default=ROOT/'ci/test-modules.toml')
    parser.add_argument('--audit-python',action='store_true',
                        help='add observed static Python import audit of tracked working tree (shadow only)')
    args=parser.parse_args()
    try:
        manifest=read_manifest(args.manifest)
        changes=json.load(sys.stdin)
        result=select(manifest,changes)
        if args.audit_python and result['mode']=='selected':
            paths=subprocess.check_output(['git','-C',str(ROOT),'ls-files','-z']).decode().split('\0')
            files={path:(ROOT/path).read_text(encoding='utf-8') for path in paths
                   if path.endswith('.py') and path.startswith(('src/','tests/'))}
            result=audit_python_imports(manifest,changes,files)
        if result['mode']!='full':
            missing=missing_test_paths(manifest,ROOT)
            if missing:
                result=_result('full',reasons=[{'reason':'manifest_test_path_missing','paths':missing}])
    except (OSError,ValueError,subprocess.SubprocessError) as exc:
        result=_result('full',reasons=[{'reason':'manifest_or_input_unavailable','detail':str(exc)}])
    print(json.dumps(result,indent=2,sort_keys=True))


if __name__=='__main__':
    main()
