"""Shadow modular selection from exact immutable Git candidate snapshots.

No network, checkout, build, CI invocation, execution of source or automatic
merge. A full result is a required future gate, not test success.
"""
from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib

from . import select_tests as selection

MANIFEST='ci/test-modules.toml'
PROTECTED_EVENTS={'merge_group','push','release','schedule','manual','workflow_dispatch'}
MAX_SOURCE_BYTES=32*1024*1024
MAX_PATHS=10_000


def parse_name_status_z(raw):
    """Parse git diff --name-status -z exactly, including both rename paths."""
    if not isinstance(raw,bytes) or (raw and not raw.endswith(b'\0')):
        raise ValueError('unterminated_nul_diff')
    if not raw:
        return []
    try:
        fields=raw[:-1].decode('utf-8').split('\0')
    except UnicodeError as error:
        raise ValueError('non_utf8_diff_path') from error
    changes=[]
    i=0
    while i<len(fields):
        status=fields[i]
        i+=1
        both=bool(re.fullmatch(r'[RC][0-9]{1,3}',status))
        need=2 if both else 1
        if len(fields)-i<need:
            raise ValueError('truncated_diff_record')
        if both:
            change={'status':status,'old_path':fields[i],'new_path':fields[i+1]}
        else:
            change={'status':status,'path':fields[i]}
        selection._changed_paths(change)
        changes.append(change)
        i+=need
        if len(changes)>MAX_PATHS:
            raise ValueError('diff_too_large')
    return changes


def _git(repo,*args,input=None):
    return subprocess.run(['git','-C',str(repo),*args],input=input,
        stdout=subprocess.PIPE,stderr=subprocess.PIPE,check=True,timeout=20).stdout


def _verify_commit(repo,sha):
    if not isinstance(sha,str) or not re.fullmatch(r'[0-9a-f]{40}',sha):
        raise ValueError('full_exact_commit_sha_required')
    if _git(repo,'cat-file','-t',sha).strip()!=b'commit':
        raise ValueError('requested_ref_not_commit')
    return sha


def _tree(repo,sha):
    raw=_git(repo,'ls-tree','-r','-l','-z',sha)
    if raw and not raw.endswith(b'\0'):
        raise ValueError('truncated_tree')
    result={}
    for entry in raw.rstrip(b'\0').split(b'\0') if raw else []:
        metadata,path=entry.split(b'\t',1)
        mode,kind,object_id,size=metadata.split()
        path=path.decode('utf-8')
        if not selection._path(path) or path in result:
            raise ValueError('malformed_tree_path')
        result[path]=(mode,kind,object_id,int(size) if size!=b'-' else -1)
        if len(result)>MAX_PATHS:
            raise ValueError('tree_too_large')
    return result


def _source_path(path):
    return path==MANIFEST or path.endswith('.py') and path.startswith(('src/','tests/'))


def _snapshots(repo,trees):
    """Read only tracked regular blobs from exact trees, not mutable filesystem."""
    objects={}
    for tree in trees:
        for path,(mode,kind,object_id,size) in tree.items():
            if not _source_path(path):
                continue
            if mode not in {b'100644',b'100755'} or kind!=b'blob' or size<0:
                raise ValueError('nonregular_source_evidence:'+path)
            if object_id in objects and objects[object_id]!=size:
                raise ValueError('inconsistent_blob_size')
            objects[object_id]=size
    if sum(objects.values())>MAX_SOURCE_BYTES:
        raise ValueError('source_evidence_too_large')
    ids=sorted(objects)
    raw=_git(repo,'cat-file','--batch',input=b''.join(obj+b'\n' for obj in ids))
    stream=io.BytesIO(raw)
    contents={}
    for obj in ids:
        size=objects[obj]
        if stream.readline()!=obj+b' blob '+str(size).encode()+b'\n':
            raise ValueError('blob_identity_mismatch')
        content=stream.read(size)
        if len(content)!=size or stream.read(1)!=b'\n':
            raise ValueError('incomplete_blob')
        contents[obj]=content
    if stream.read(1):
        raise ValueError('unexpected_blob_data')
    return [{path:contents[entry[2]] for path,entry in tree.items() if _source_path(path)}
            for tree in trees]


def _snapshot_roots(changes):
    old=set()
    new=set()
    for change in changes:
        status=change['status']
        if status.startswith(('R','C')):
            old.add(change['old_path'])
            new.add(change['new_path'])
        else:
            if status!='A':
                old.add(change['path'])
            if status!='D':
                new.add(change['path'])
    return old,new


def _required_files(manifest):
    files=set(manifest['policy_tests'])
    for module in manifest['modules'].values():
        files.update(module['tests']+module['boundary'])
    return files


def _full(reason,identity,**detail):
    return {**selection._result('full',reasons=[{'reason':reason,**detail}]),**identity}


def select_git(repo,base_sha,head_sha,*,event):
    """Fail closed on ambiguous refs, snapshots, diff, events or graph evidence."""
    identity={'base_sha':base_sha,'head_sha':head_sha,'event':event}
    try:
        _verify_commit(repo,base_sha)
        _verify_commit(repo,head_sha)
        if event in PROTECTED_EVENTS:
            return _full('protected_or_integrated_event',identity)
        if event!='pull_request':
            return _full('unrecognized_event',identity)
        # A divergent source branch isn't proof of the actual tested merge
        # candidate. Requiring a base-ancestor candidate avoids stale target
        # changes being omitted; no implicit fetch/rebase is attempted.
        if _git(repo,'merge-base',base_sha,head_sha).strip()!=base_sha.encode():
            return _full('base_not_ancestor_of_tested_candidate',identity)
        raw=_git(repo,'diff','--name-status','-z','--find-renames','--find-copies',
                 '--no-ext-diff','--no-textconv',base_sha,head_sha,'--')
        changes=parse_name_status_z(raw)
        identity.update(changes=changes,diff_sha256=hashlib.sha256(raw).hexdigest())
        trees=[_tree(repo,sha) for sha in (base_sha,head_sha)]
        snapshots=_snapshots(repo,trees)
        identity['python_graph_source_sha256']={label:hashlib.sha256(json.dumps(
            {path:entry[2].decode('ascii') for path,entry in tree.items() if _source_path(path)},
            sort_keys=True).encode()).hexdigest() for label,tree in zip(('base','head'),trees)}
        if any(MANIFEST not in snap for snap in snapshots):
            return _full('manifest_missing_from_exact_tree',identity)
        base_manifest,head_manifest=[snap[MANIFEST] for snap in snapshots]
        identity['manifest_sha256']=hashlib.sha256(head_manifest).hexdigest()
        if base_manifest!=head_manifest:
            return _full('manifest_changed_requires_full_review',identity)
        manifest=tomllib.loads(head_manifest.decode('utf-8'))
        result=selection.select(manifest,changes)
        if result['requires_full_suite']:
            return {**result,**identity}
        missing=set()
        for tree in trees:
            missing.update(path for path in _required_files(manifest)
                           if path not in tree or tree[path][0] not in {b'100644',b'100755'})
        if missing:
            return _full('manifest_test_path_missing_from_exact_tree',identity,paths=sorted(missing))
        if result['mode']=='docs_only':
            return {**result,**identity}
        audits={}
        reasons=list(result['reasons'])
        for label,snapshot,roots in zip(('base','head'),snapshots,_snapshot_roots(changes)):
            files={p:body.decode('utf-8') for p,body in snapshot.items() if p!=MANIFEST}
            audit=selection.audit_python_imports(manifest,changes,files,selection=result,roots=roots)
            if audit['requires_full_suite']:
                reasons.extend({**reason,'graph_revision':label}
                    for reason in audit['reasons'][len(result['reasons']):])
            else:
                audits[label]=audit.get('import_audit',{})
        if len(audits)!=2:
            return {**selection._result('full',modules=result['modules'],
                                       tests=manifest['policy_tests'],reasons=reasons),**identity}
        return {**result,**identity,'import_audit':audits}
    except (OSError,ValueError,UnicodeError,KeyError,TypeError,subprocess.SubprocessError) as error:
        # Never publish arbitrary Git stderr, source or malformed request values.
        detail=str(error) if isinstance(error,ValueError) else type(error).__name__
        return _full('git_evidence_unavailable',identity,detail=detail)


def workflow_shadow(repo,env):
    """Use exactly the event's tested merge candidate, not a moving PR ref."""
    event=env.get('GITHUB_EVENT_NAME','')
    candidate=env.get('GITHUB_SHA','')
    base=env.get('USERIO_PR_BASE_SHA','')
    source=env.get('USERIO_PR_HEAD_SHA','')
    identity={'event':event,'base_sha':base,'head_sha':candidate,
              'pr_head_sha':source}
    if event in PROTECTED_EVENTS:
        return _full('protected_or_integrated_event',identity)
    if event!='pull_request':
        return _full('unrecognized_event',identity)
    try:
        for sha in (base,source,candidate):
            _verify_commit(repo,sha)
        if _git(repo,'rev-parse','HEAD').strip()!=candidate.encode():
            return _full('checkout_not_event_candidate',identity)
        parents=_git(repo,'show','-s','--format=%P',candidate).decode('ascii').split()
        if parents!=[base,source]:
            return _full('candidate_parents_not_exact_event_base_and_head',identity)
        return {**select_git(repo,base,candidate,event=event),'pr_head_sha':source}
    except (OSError,ValueError,UnicodeError,subprocess.SubprocessError):
        return _full('workflow_git_evidence_unavailable',identity)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--repo',type=Path,default=Path.cwd())
    parser.add_argument('--base')
    parser.add_argument('--head')
    parser.add_argument('--event')
    parser.add_argument('--workflow-shadow',action='store_true')
    args=parser.parse_args()
    if args.workflow_shadow:
        if any(v is not None for v in (args.base,args.head,args.event)):
            parser.error('workflow shadow uses event environment only')
        result=workflow_shadow(args.repo,os.environ)
    else:
        if any(v is None for v in (args.base,args.head,args.event)):
            parser.error('--base, --head and --event are required')
        result=select_git(args.repo,args.base,args.head,event=args.event)
    print(json.dumps(result,indent=2,sort_keys=True))


if __name__=='__main__':
    main()
