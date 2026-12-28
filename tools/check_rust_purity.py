"""Experimental opt-in Rust dependency/effect boundary lint (stdlib only).

This deliberately recognizes a conservative subset of Rust syntax. A clear
boundary is not proof of semantic purity. Unknown modules are unclassified;
the tool never labels existing code pure by default.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
from typing import NamedTuple


class Token(NamedTuple):
    value: str
    line: int


_RAW = re.compile(r'(?:br|cr|r)(?P<hashes>\#{0,255})"')
_IDENT = re.compile(r'[A-Za-z_][A-Za-z0-9_]*')
_RAW_IDENT = re.compile(r'r#([A-Za-z_][A-Za-z0-9_]*)')
_CHAR = re.compile(r"(?:b)?'(?:\\(?:u\{[0-9a-fA-F_+]+\}|x[0-9a-fA-F]{2}|[^\n])|[^'\\\n])'")
_LIFETIME = re.compile(r"'[A-Za-z_][A-Za-z0-9_]*")
_FORBIDDEN = {
    'unsafe','extern','async','await','yield','static','mod','macro_rules',
    'asm','global_asm','thread_local','include','include_bytes','include_str',
    'env','option_env','unimplemented','todo','print','println','eprint','eprintln',
    'dbg','panic','HashMap','HashSet','RandomState','Mutex','RwLock','OnceLock',
    'OnceCell','AtomicBool','AtomicUsize','AtomicPtr','RefCell','UnsafeCell',
}
_ALLOWED_MACROS = {
    'vec','format','matches','assert','assert_eq','assert_ne','debug_assert',
    'debug_assert_eq','debug_assert_ne','unreachable',
}
_STD_SUBMODULES = {
    'array','boxed','cmp','collections','convert','default','fmt','hash','iter',
    'marker','mem','num','ops','option','primitive','result','slice','str','string','tuple','vec',
}
_BUILTIN_ROOTS = {
    'Self','Option','Result','Some','None','Ok','Err','Vec','String','Box',
    'BTreeMap','BTreeSet','VecDeque','BinaryHeap','Ordering','char','str',
    'bool','usize','isize','u8','u16','u32','u64','u128','i8','i16','i32','i64',
    'i128','f32','f64','Iterator','From','Into','TryFrom','TryInto','Default',
}
_ATTRIBUTES = {'allow','warn','deny','forbid','cfg','inline','must_use','repr',
               'doc','test','cold','track_caller','non_exhaustive'}
_DERIVES = {'Clone','Copy','Debug','Default','Eq','PartialEq','Ord','PartialOrd','Hash'}


def tokens(text: str) -> list[Token]:
    """Skip nested comments, strings/raw/byte literals; keep lifetime tokens."""
    pos=0
    line=1
    out=[]
    while pos<len(text):
        start=pos
        char=text[pos]
        if char.isspace():
            pos+=1
        elif text.startswith('//',pos):
            end=text.find('\n',pos)
            pos=len(text) if end<0 else end
        elif text.startswith('/*',pos):
            pos+=2
            depth=1
            while depth and pos<len(text):
                if text.startswith('/*',pos):
                    depth+=1
                    pos+=2
                elif text.startswith('*/',pos):
                    depth-=1
                    pos+=2
                else:
                    pos+=1
            if depth:
                raise ValueError(f'line {line}: unterminated block comment')
        else:
            raw=_RAW.match(text,pos)
            quoted=text.startswith(('"','b"','c"'),pos)
            literal=_CHAR.match(text,pos) if char in "'b" else None
            if raw:
                end=text.find('"'+raw.group('hashes'),raw.end())
                if end<0:
                    raise ValueError(f'line {line}: unterminated raw string')
                pos=end+1+len(raw.group('hashes'))
                out.append(Token('<literal>',line))
            elif quoted:
                pos=text.index('"',pos)+1
                while pos<len(text) and text[pos]!='"':
                    pos+=2 if text[pos]=='\\' else 1
                if pos>=len(text):
                    raise ValueError(f'line {line}: unterminated string')
                pos+=1
                out.append(Token('<literal>',line))
            elif literal:
                pos=literal.end()
                out.append(Token('<literal>',line))
            elif char=="'":
                lifetime=_LIFETIME.match(text,pos)
                if not lifetime:
                    raise ValueError(f'line {line}: unsupported character/lifetime syntax')
                pos=lifetime.end()
                out.append(Token(lifetime.group(),line))
            else:
                ident=_RAW_IDENT.match(text,pos) or _IDENT.match(text,pos)
                if ident:
                    pos=ident.end()
                    value=ident.group(1) if ident.re is _RAW_IDENT else ident.group()
                elif text.startswith('::',pos):
                    pos+=2
                    value='::'
                elif char.isascii() and char.isprintable():
                    pos+=1
                    value=char
                else:
                    raise ValueError(f'line {line}: unsupported non-ASCII code token')
                out.append(Token(value,line))
        line+=text.count('\n',start,pos)
    return out


def _module(value):
    return isinstance(value,str) and re.fullmatch(r'crate(?:::[A-Za-z_][A-Za-z0-9_]*)+',value)


def _file(value):
    return (isinstance(value,str) and value.endswith('.rs') and '\\' not in value
            and all(part not in {'','.','..'} for part in value.split('/')))


def _use_paths(values):
    """Expand simple paths and grouped imports. Glob imports are rejected."""
    i=0
    result=[]

    def peek():
        return values[i] if i<len(values) else None

    def tree(prefix=()):
        nonlocal i
        path=prefix
        if peek()=='::':
            i+=1
        while True:
            value=peek()
            if value=='{':
                i+=1
                while peek()!='}':
                    tree(path)
                    if peek()==',':
                        i+=1
                    elif peek()!='}':
                        raise ValueError('malformed grouped import')
                i+=1
                return
            if value=='*':
                raise ValueError('glob import hides dependency direction')
            if value is None or not _IDENT.fullmatch(value):
                raise ValueError('unsupported import syntax')
            i+=1
            if value=='self' and path:
                value=path[-1]
            else:
                path+= (value,)
            if peek()=='::':
                i+=1
                continue
            alias=value
            if peek()=='as':
                i+=1
                alias=peek()
                if not alias or not _IDENT.fullmatch(alias):
                    raise ValueError('invalid import alias')
                i+=1
            result.append((path,alias))
            return
    tree()
    if i!=len(values) or not result:
        raise ValueError('unparsed or empty import tokens')
    return result


def _dependency(path, current, by_module, local_roots=()):
    first=path[0]
    if first in {'core','std','alloc'}:
        if len(path)<2 or path[1] not in _STD_SUBMODULES:
            return 'unreviewed or effectful standard-library dependency'
        if any(part in _FORBIDDEN for part in path):
            return 'effectful standard-library symbol'
        return None
    if first in {'crate','self','super'}:
        if first=='self':
            path=current+path[1:]
        elif first=='super':
            prefix=current
            while path and path[0]=='super':
                prefix=prefix[:-1]
                path=path[1:]
            path=prefix+path
        owner=next((by_module[prefix] for n in range(len(path),0,-1)
                    if (prefix:='::'.join(path[:n])) in by_module),None)
        if owner is None:
            return 'unclassified crate module dependency'
        if owner!='pure':
            return 'pure module may not depend on an effectful module'
        return None
    if first in local_roots or first in _BUILTIN_ROOTS:
        return None
    return 'unreviewed dependency root '+first


def _lint(text,module,by_module):
    current=tuple(module.split('::'))
    lex=tokens(text)
    values=[t.value for t in lex]
    violations=[]
    consumed=set()
    roots=set(_BUILTIN_ROOTS)

    def report(i,message):
        violations.append({'line':lex[i].line,'reason':message})
    # Locally declared data types can be used with Type::associated_function.
    for i,value in enumerate(values[:-1]):
        if value in {'struct','enum','type'} and _IDENT.fullmatch(values[i+1]):
            roots.add(values[i+1])
    for i,value in enumerate(values):
        if value=='use':
            try:
                end=values.index(';',i+1)
                for path,alias in _use_paths(values[i+1:end]):
                    problem=_dependency(path,current,by_module)
                    if problem:
                        report(i,problem+': '+'::'.join(path))
                    roots.add(alias)
                consumed.update(range(i+1,end))
            except ValueError as exc:
                report(i,str(exc))
        elif value=='#':
            j=i+1
            if j<len(values) and values[j]=='!':
                j+=1
            if j>=len(values) or values[j]!='[' or j+1>=len(values):
                report(i,'unreviewed attribute syntax')
                continue
            try:
                end=values.index(']',j+1)
            except ValueError:
                report(i,'unterminated attribute')
                continue
            attribute=values[j+1]
            if attribute=='derive':
                derive=values[j+2:end]
                if (len(derive)<3 or derive[0]!='(' or derive[-1]!=')'
                        or any(v not in _DERIVES|{','} for v in derive[1:-1])):
                    report(i,'unreviewed derive/procedural macro')
            elif attribute not in _ATTRIBUTES:
                report(i,'unreviewed attribute: '+attribute)
            consumed.update(range(i+1,end))
    for i,value in enumerate(values):
        if value in _FORBIDDEN:
            report(i,'effectful or unsupported token: '+value)
        if i in consumed:
            continue
        if _IDENT.fullmatch(value) and i+1<len(values) and values[i+1]=='!' and value not in _ALLOWED_MACROS:
            report(i,'unreviewed macro: '+value)
        if not _IDENT.fullmatch(value) or i+1>=len(values) or values[i+1]!='::':
            continue
        if i>=2 and values[i-1]=='::' and _IDENT.fullmatch(values[i-2]):
            continue
        j=i+1
        path=[value]
        while j+1<len(values) and values[j]=='::' and _IDENT.fullmatch(values[j+1]):
            path.append(values[j+1])
            j+=2
        if len(path)>1:
            problem=_dependency(tuple(path),current,by_module,roots)
            if problem:
                report(i,problem+': '+'::'.join(path))
    return violations


def check(manifest, sources):
    """Classify all supplied files, enforce opt-in only, fail closed on bad input."""
    result={'ok':True,'semantic_purity_proven':False,'modules':{},'errors':[],
            'pure_modules_checked':0,'unclassified_modules':0}
    by_module={}
    try:
        if not isinstance(manifest,dict) or not isinstance(sources,dict):
            raise ValueError('manifest and sources must be maps')
        for path,record in manifest.items():
            if (not _file(path) or not isinstance(record,dict)
                    or set(record)!={'module','kind'} or not _module(record['module'])
                    or record['kind'] not in {'pure','effectful'}):
                raise ValueError('invalid module declaration: '+str(path))
            if record['module'] in by_module:
                raise ValueError('duplicate module identity: '+record['module'])
            by_module[record['module']]=record['kind']
        for path in sorted(set(manifest)|set(sources)):
            record=manifest.get(path)
            if not _file(path):
                raise ValueError('invalid source path: '+str(path))
            if record is None:
                status='unclassified'
                result['unclassified_modules']+=1
                violations=[]
            elif path not in sources:
                status='missing_declared_module'
                violations=[{'line':0,'reason':'declared source missing'}]
            elif record['kind']=='effectful':
                status='effectful_declared'
                violations=[]
            else:
                result['pure_modules_checked']+=1
                try:
                    violations=_lint(sources[path],record['module'],by_module)
                except (TypeError,ValueError) as exc:
                    violations=[{'line':0,'reason':str(exc)}]
                status='pure_boundary_violation' if violations else 'pure_boundary_clear'
            result['modules'][path]={'status':status,'violations':violations}
            if violations:
                result['ok']=False
        if result['pure_modules_checked']==0:
            result['ok']=False
            result['errors'].append('no pure modules were checked')
    except (TypeError,ValueError) as exc:
        result['ok']=False
        result['errors'].append(str(exc))
    return result


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('manifest',type=Path,help='JSON module-path declarations')
    parser.add_argument('--root',type=Path,default=Path.cwd())
    args=parser.parse_args()
    try:
        manifest=json.loads(args.manifest.read_text())
        root=args.root.resolve()
        sources={}
        for path in sorted(root.rglob('*.rs')):
            # Never read a symlinked source outside the explicitly selected root.
            if path.is_symlink() or not path.resolve().is_relative_to(root):
                continue
            rel=path.relative_to(root).as_posix()
            # Unknown/effectful source content is not needed for inventory.
            if isinstance(manifest,dict) and isinstance(manifest.get(rel),dict) and manifest[rel].get('kind')=='pure':
                sources[rel]=path.read_text()
            else:
                sources[rel]=''
        result=check(manifest,sources)
    except (OSError,ValueError) as exc:
        result={'ok':False,'semantic_purity_proven':False,'modules':{},'errors':[str(exc)]}
    print(json.dumps(result,indent=2,sort_keys=True))
    return 0 if result['ok'] else 1


if __name__=='__main__':
    raise SystemExit(main())
