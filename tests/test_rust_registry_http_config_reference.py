"""Execute only legacy HTTP constructor and fixed read limit metadata, no transport."""
import ast
import json
import urllib.parse
from pathlib import Path
from types import SimpleNamespace
ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-provider-http/tests/fixtures/registry_http_config.json"

def reference():
    tree=ast.parse((ROOT/"src/universal_userio/connector_contract.py").read_text())
    cls=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=="HttpConnector")
    constructor=next(n for n in cls.body if isinstance(n,ast.FunctionDef) and n.name=="__init__")
    request=next(n for n in cls.body if isinstance(n,ast.FunctionDef) and n.name=="_request")
    scope=dict(urllib=SimpleNamespace(parse=urllib.parse),DEFAULT_HTTP_BYTES=2*1024*1024,MAX_HTTP_BYTES=20*1024*1024)
    policy=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=="http_download_policy")
    exec(compile(ast.Module(body=[constructor,policy],type_ignores=[]),"<legacy HTTP metadata>","exec"),scope)
    limit_assigns=[n for n in ast.walk(request) if isinstance(n,ast.Assign) and isinstance(n.targets[0],ast.Name)
                   and n.targets[0].id in ("limit","operation","floor","timeout")]
    assert len(limit_assigns)==4
    limit_code=compile(ast.Module(body=limit_assigns,type_ignores=[]),"<legacy response limits>","exec")
    method=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="media"
                and any(isinstance(c,ast.Constant) and c.value=="invalid_attachment_index" for c in ast.walk(n)))
    index_check=next(n for n in method.body if isinstance(n,ast.If) and any(
        isinstance(c,ast.Constant) and c.value=="invalid_attachment_index" for c in ast.walk(n)))
    index_code=compile(ast.Module(body=[index_check],type_ignores=[]),"<legacy attachment index>","exec")
    def fixed_path(name):
        fn=next(n for n in cls.body if isinstance(n,ast.FunctionDef) and n.name==name)
        found=next(n for n in ast.walk(fn) if isinstance(n,ast.Call) and isinstance(n.func,ast.Attribute)
                   and n.func.attr=="_request")
        return found.args[0].value
    cases=[]
    default=2*1024*1024
    def evaluate(endpoint,token_file,max_bytes,max_index,operation,index):
        obj=SimpleNamespace()
        try:
            scope["__init__"](obj,endpoint,token_file=token_file)
        except ValueError as exc:
            expected={"error":"endpoint" if str(exc)=="invalid connector URL" else "token_file"}
        else:
            try: scope["http_download_policy"](max_bytes,max_index)
            except ValueError: expected={"error":"limits"}
            else:
                ns=dict(scope,self=obj,body=None if operation=="capabilities" else {"operation":operation},
                    download_limit=max_bytes if operation=="download" else None,
                    max_index=max_index,attachment_index=index)
                try:
                    if operation=="download": exec(index_code,ns)
                except ValueError: expected={"error":"index"}
                else:
                    exec(limit_code,ns)
                    expected=dict(base=obj.base_url,path=fixed_path("capabilities" if operation=="capabilities" else "execute"),
                                  operation=ns["operation"],timeout=ns["timeout"],response_bytes=ns["limit"],
                                  download_max_bytes=max_bytes if operation=="download" else None,
                                  index=index if operation=="download" else None)
        cases.append(dict(endpoint=endpoint,token_file=token_file,max_bytes=max_bytes,max_index=max_index,
                          operation=operation,index=index,expected=expected))
    for endpoint in ("https://fixture.invalid","HTTP://fixture.invalid:80/path///",
        "http://[::1]:8080/path","https://fixture.invalid/a@b","https://fixture.invalid/a%20b/",
        "ftp://fixture.invalid","http:///fixture.invalid","http:fixture.invalid",
        "https://u@fixture.invalid","https://u:p@fixture.invalid",
        "https://fixture.invalid?a=1","https://fixture.invalid#fragment",""):
        evaluate(endpoint,"fictional-ref",default,99,"history_page",0)
    for token in ("","fictional-ref","relative/fictional-ref"," "):
        evaluate("https://fixture.invalid/path/",token,default,99,"capabilities",0)
    for bytes,index_max in ((1,0),(2,1),(3,2),(default,99),(20*1024*1024,99),(0,99),(20*1024*1024+1,99),(default,100)):
        for idx in (0,1,index_max,index_max+1,False,1.0,"1",None):
            evaluate("https://fixture.invalid/","fictional-ref",bytes,index_max,"download",idx)
    return cases

def test_exact_ordinary_legacy_constructor_and_read_limits_reference():
    assert reference()==json.loads(FIXTURE.read_text())
