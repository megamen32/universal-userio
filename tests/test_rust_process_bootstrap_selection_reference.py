"""Exact finite nonsecret legacy startup timing selection, source only."""
import ast
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RUST = ROOT / "rust/userio-native-server/src/process_bootstrap_selection.rs"


def expression(file, cls, method, attr=None):
    tree = ast.parse((ROOT / "src/universal_userio" / file).read_text())
    target = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == cls)
    fn = next(n for n in target.body if isinstance(n, ast.FunctionDef) and n.name == method)
    if attr:
        return next(n.value for n in fn.body if isinstance(n, ast.Assign)
                    and any(isinstance(t, ast.Attribute) and t.attr == attr for t in n.targets))
    return next(n for n in ast.walk(fn) if isinstance(n,ast.Call)
                and isinstance(n.func,ast.Name) and n.func.id == "max")


def test_actual_legacy_finite_clamps_and_empty_default():
    summary=expression("runtime.py","SummaryCacheMaintenance","__init__","_interval")
    reconcile=expression("delivery_reconciliation.py","TelegramDeliveryReconciliationWorker","__init__","interval_seconds")
    drain=expression("graceful_stop.py","InFlight","drain")
    cases=[
        (summary,"interval_seconds",3600.0,[("",3600.0),("1",60.0),("90000",86400.0),(" 120.5 ",120.5)]),
        (reconcile,"interval_seconds",5.0,[("",5.0),("0",1.0),("100",60.0),("2.5",2.5)]),
        (drain,"timeout",3.0,[("",3.0),("-4",0.0),("0",0.0),("2.5",2.5)]),
    ]
    for expr,name,default,values in cases:
        compiled=compile(ast.Expression(expr),"legacy timing","eval")
        for raw,want in values:
            assert eval(compiled,{}, {name:float(raw or default)})==want


def test_actual_fixed_process_source_and_no_probe_activation():
    source=RUST.read_text()
    for name in (
        "USERIO_SUMMARY_MAINTENANCE_SECONDS","USERIO_MATRIX_INBOUND_ACCOUNTS",
        "USERIO_QUESTION_PHONE_ENABLED","USERIO_TELEMOST_LOCAL","USERIO_TELEMOST_SSH_HOST",
        "USERIO_TELEGRAM_DELIVERY_RECONCILE_POLL_SECONDS","USERIO_SHUTDOWN_DRAIN_SECONDS",
    ):
        assert name in source
    assert "voice_runtime_plan(" in source and "recorder_mode(" in source
    assert "std::env::var_os" in source and "is_finite()" in source
    assert ".clamp(60.0, 86_400.0)" in source and ".clamp(1.0, 60.0)" in source
    assert "select_current_process_shutdown_drain" in source
    assert "Command::" not in source and "Connection::open" not in source
    assert "pub fn " not in source and "std::env::vars" not in source
    main=(ROOT/"rust/userio-native-server/src/main.rs").read_text()
    assert "select_current_process_nonsecret_startup" not in main
    assert "runtime.route(request.method().as_str(), request.url())" in main
