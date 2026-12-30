"""Execute existing Python fuzzy loop over synthetic already-scoped ordered IDs.

The old implementation materializes global IDs. This fixture uses only eligible
fictional rows, so old per-page score/budget ordering is a reference for the
native scoped cursor, not a claim about global cutoff or deadline parity.
"""
import ast
import json
from functools import lru_cache
from pathlib import Path
from types import SimpleNamespace
from universal_userio.search import _typo_score, _distance, FUZZY_PAGE

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures"
FIXTURE_NAMES = ('search_fuzzy_coordinator.json', 'search_fuzzy_coordinator_budget.json')


def old_loop():
    module = ast.parse((ROOT / "src/universal_userio/search.py").read_text())
    fn = next(n for n in module.body if isinstance(n,ast.FunctionDef) and n.name=="_fuzzy_message_rows")
    start = next(i for i,n in enumerate(fn.body) if isinstance(n,ast.AnnAssign) and ast.unparse(n.target)=="found")
    stop = next(i for i,n in enumerate(fn.body) if isinstance(n,ast.Assign) and ast.unparse(n.targets[0])=="scores")
    assert any(isinstance(n,ast.While) for n in fn.body[start:stop])
    return compile(ast.Module(body=fn.body[start:stop+1],type_ignores=[]),"<existing fuzzy loop>","exec")


def reference(case):
    rows={}
    for run in case["runs"]:
        for _ in range(run["count"]):
            i=len(rows)+1
            rows[i]={"id":i,"message_rowid":i+100_000,"text":run["text"]}
    old_requests=[]
    def read(_deadline,_db,_sql,values):
        ids=json.loads(values[-1])
        old_requests.append(len(ids))
        return [rows[doc] for doc in ids]
    offset,limit=case["result_offset"],case["result_limit"]
    ns={"ranked_ids":list(rows),"tokens":case["tokens"],"offset":offset,"limit":limit,
        "seen":set(case["seen"]),"args":["fixture","fixture"],"texts":"fixture",
        "fuzzy_match":"synthetic","time":SimpleNamespace(monotonic=lambda:0),"deadline":2,
        "FUZZY_PAGE":FUZZY_PAGE,"db":None,"json":json,"_rows_until":read,"evaluator":None,
        "_typo_score":_typo_score,"near":lru_cache(maxsize=32768)(_distance)}
    exec(old_loop(),ns)
    initial=2_000*max(4,min(64,2+(offset+limit)//50))
    remaining=initial
    cursor=0
    requests=[]
    for count in old_requests:
        requests.append([cursor,min(FUZZY_PAGE,remaining)])
        cursor+=count
        remaining-=count
    assert remaining==ns["left"]
    if len(ns["found"])>=offset+limit:
        stop="enough_candidates"
    elif remaining==0:
        stop="budget_exhausted"
    else:
        stop="input_exhausted"
        # Old materialized list already knows it has no next ID. The scoped
        # reader needs a completed empty page after an exactly full last page.
        if not old_requests or old_requests[-1]==FUZZY_PAGE:
            requests.append([cursor,min(FUZZY_PAGE,remaining)])
    return {"requests":requests,"remaining":remaining,"stop":stop,
            "rows":[{"document":doc,"distance":d,"score":1/(1+d)} for doc,d in ns["scores"].items()]}


def cases():
    seeds=[
        ("empty",[],[],0,2),
        ("short_nonmatches",[(4,"zzzzzzzzzz")],[],0,2),
        ("exactly_full_no_matches",[(250,"zzzzzzzzzz")],[],0,2),
        ("second_page_first_match",[(250,"zzzzzzzzzz"),(1,"abcdefghix")],[],0,1),
        ("exact_seen_and_tie",[(1,"abcdefghix"),(2,"abcdefghxj"),(1,"abcdefxxij")],[100001],1,2),
        ("enough_full_batch",[(250,"abcdefghix"),(20,"abcdefghxx")],[],0,3),
        ("budget_nonmatches",[(8001,"zzzzzzzzzz")],[],0,2),
        ("exact_seen_counts_budget",[(250,"abcdefghix"),(1,"abcdefghxx")],list(range(100001,100251)),0,1),
    ]
    result=[]
    for name,runs,seen,offset,limit in seeds:
        case={"name":name,"tokens":["abcdefghij"],"runs":[{"count":n,"text":text} for n,text in runs],
              "seen":seen,"result_offset":offset,"result_limit":limit}
        # Existing ranker's exact-seen set is bounded to 200 rows.
        if len(seen)>200:
            case["seen"]=seen[:200]
            case["runs"]=[{"count":200,"text":"abcdefghix"},{"count":50,"text":"zzzzzzzzzz"},{"count":1,"text":"abcdefghxx"}]
        case["expected"]=reference(case)
        result.append(case)
    return result


def test_native_fuzzy_scoped_coordinator_reference():
    assert [case for name in FIXTURE_NAMES for case in json.loads((FIXTURE / name).read_text())]==cases()


if __name__=="__main__":
    import sys
    if sys.argv[1:] == ["--write-fixtures"]:
        generated = cases()
        cutoffs = [0, 7, None]
        for name, start, end in zip(FIXTURE_NAMES, cutoffs, cutoffs[1:]):
            (FIXTURE / name).write_text(json.dumps(generated[start:end], ensure_ascii=False, indent=2) + "\n")
    else:
        print(json.dumps(cases(),ensure_ascii=False,indent=2))
