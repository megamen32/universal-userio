"""Trace the actual legacy maintenance using fictional text, no database/effect."""
import ast
from pathlib import Path
from types import SimpleNamespace

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"
CORE=ROOT/"rust/userio-core/src"
STORE=ROOT/"src/universal_userio/store.py"

def test_existing_prefix_and_stale_helpers_connected_without_effects():
    source=(RUST/"summary_maintenance_proposal_compose.rs").read_text()
    assert "mod summary_maintenance_proposal_compose;" in (RUST/"summary_retention_private_plan.rs").read_text()
    assert "prefix_for_tokens" in next(line for line in (CORE/"lib.rs").read_text().splitlines() if line.startswith("pub use context_budget::"))
    for fragment in ("&ExistingBootstrapObservation","owner.configured_facts().user_id()",
        "summary_token_budget","summary_retention_days","prefix_for_tokens(","stale_candidates(",
        "MissingGlobalOwnerEnumeration","MissingVerifiedWriterOwner","MissingCompleteWriterSnapshot",
        "MissingVerifiedContextProjection","MissingObservedBodyOrderProof"):
        assert fragment in source
    body=source.split("pub(crate) fn compose_summary_maintenance_proposals",1)[1]
    assert body.index("prefix_for_tokens(")<body.index("stale_candidates(")
    assert "rusqlite" not in source and "execute(" not in source and "UPDATE " not in source and "DELETE " not in source
    assert "MissingPostBasePhase::WritableCustody" in (RUST/"ordinary_postbase_fixed_constructor.rs").read_text()

def legacy(sample):
    tree=ast.parse(STORE.read_text())
    funcs=[n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name in {"_cache_channel","_estimated_tokens","_prefix_for_tokens"}]
    clazz=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=="SQLiteUserIOStore")
    methods=[n for n in clazz.body if isinstance(n,ast.FunctionDef) and n.name in {"_summary_cache_enabled_for","_purge_conversation_summaries"}]
    namespace={"time":SimpleNamespace(time=sample),"store_read_evaluator":lambda _:None}
    extra={"type_params": []} if "type_params" in ast.ClassDef._fields else {}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[*funcs,ast.ClassDef(name="FixtureLegacy",bases=[],keywords=[],body=methods,decorator_list=[],**extra)],type_ignores=[])),"<fictional legacy>","exec"),namespace)
    return namespace["FixtureLegacy"]()

class Capture:
    def __init__(self,metadata,texts):
        self.metadata=metadata
        self.texts=texts
        self.calls=[]
    def execute(self,sql,args=()):
        stripped=sql.strip()
        if stripped.startswith("SELECT s.conversation_id"):
            assert args==("fixture-owner",)
            return SimpleNamespace(fetchall=lambda:self.metadata)
        if stripped.startswith("SELECT conversation_id,summary"):
            assert args==("fixture-owner",)
            return SimpleNamespace(fetchall=lambda:self.texts)
        if stripped.startswith("UPDATE conversation_summaries"):
            self.calls.append(("trim",args))
            return SimpleNamespace(rowcount=1)
        if stripped.startswith("DELETE FROM conversation_summaries"):
            self.calls.append(("stale",args))
            return SimpleNamespace(rowcount=len(args)-1)
        raise AssertionError("Unexpected legacy query")

def metadata(id,time,source="telegram",kind="direct"):
    return {"conversation_id":id,"source":source,"conversation_kind":kind,"updated_at":time}

def settings(retention,channels=None):
    return {"summary_retention_days":retention,"summary_token_budget":64,
            "cache_channels":{"telegram":True} if channels is None else channels,
            "cache_conversation_kinds":{"direct":True}}

def test_actual_legacy_fictional_unicode_strip_and_trim_even_stale_before_delete():
    samples=[]
    def sample():
        samples.append(1)
        return 1000000.0
    store=legacy(sample)
    capture=Capture([metadata("stale",913599),metadata("fresh",999999),metadata("boundary",913600)],
        [{"conversation_id":"fresh","summary":"  fictional  "},
         {"conversation_id":"stale","summary":"\u001c "+"x"*200+" "},
         {"conversation_id":"boundary","summary":"already"}])
    store._connection=capture
    store.context_settings=lambda **_:settings(1)
    assert store._purge_conversation_summaries(user_id="fixture-owner")==1
    assert samples==[1]
    assert capture.calls==[
        ("trim",("fictional","fixture-owner","fresh")),
        ("trim",("x"*192,"fixture-owner","stale")),
        ("stale",("fixture-owner","stale")),
    ]

def test_retention_zero_never_samples_time_but_still_trims_and_observes_stale():
    def unexpected(): raise AssertionError("retention zero must not read time")
    store=legacy(unexpected)
    capture=Capture([metadata("disabled",1),metadata("gone",2,None,None)],
        [{"conversation_id":"gone","summary":"  fictional  "},
         {"conversation_id":"disabled","summary":"already"}])
    store._connection=capture
    store.context_settings=lambda **_:settings(0,channels={})
    assert store._purge_conversation_summaries(user_id="fixture-owner")==2
    assert capture.calls==[("trim",("fictional","fixture-owner","gone")),
                           ("stale",("fixture-owner","disabled","gone"))]
