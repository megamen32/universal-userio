"""Offline standalone Rust/Python prepared-command comparison, Linux only.

The benchmark method is component-level, not a full service/end-to-end test.
The two measured children are separate pure Python and native Rust processes;
the Python controller generates inputs, launches both and compares outputs.
No credentials, provider operations, database, network or live records.
"""
from __future__ import annotations
import argparse
import ast
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
AUTHOR_FIELDS = ("author_id", "author_name", "author_username", "author_first_name",
                 "author_last_name", "reply_to_message_id", "reply_to_msg_id",
                 "reply_to_top_id", "thread_id")
FLAGS = ("forum_topic", "is_exact_account_mention", "is_reply_to_account")


def canonical(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, allow_nan=False,
                      separators=(",", ":")).encode()


def sha(data):
    return hashlib.sha256(data).hexdigest()


def file_sha(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def source_provenance(root, hashes):
    env = {"PATH": os.defpath, "LC_ALL": "C.UTF-8", "GIT_NO_LAZY_FETCH": "1"}
    def git(*args):
        return subprocess.check_output(["git", "-C", str(root), *args], env=env)
    revision = git("rev-parse", "HEAD").decode().strip()
    for name, actual in hashes.items():
        committed = sha(git("show", f"{revision}:src/universal_userio/{name}"))
        if actual != committed:
            raise ValueError(f"uncommitted source reference: {name}")
    return revision


def prepare_reference(source_root, target):
    """Extract exact existing reference definitions, not the runtime import graph."""
    root = Path(source_root) / "src/universal_userio"
    found = {}
    definitions = ["from __future__ import annotations", "import re",
                   "class CoreBindingError(Exception): pass"]
    for filename, names in (
        ("source_projection.py", ("canonical_author", "canonical_source")),
        ("contact_projection.py", ("_python_reference",)),
        ("search.py", ("_distance", "_fts_terms", "_fuzzy_score")),
    ):
        data = (root / filename).read_bytes()
        found[filename] = sha(data)
        tree = ast.parse(data.decode())
        for name in names:
            nodes = [node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == name]
            if len(nodes) != 1:
                raise ValueError(f"reference definition changed: {name}")
            node = nodes[0]
            if name == "_fuzzy_score":
                # Preserve the existing Python scoring tail verbatim as AST;
                # tokens/exact/words are already prepared by the fixture.
                starts = [i for i, stmt in enumerate(node.body)
                          if isinstance(stmt, ast.If) and ast.unparse(stmt.test) == "near is None"]
                if len(starts) != 1:
                    raise ValueError("reference fuzzy scoring boundary changed")
                prepared = ast.parse("def prepared_fuzzy_score(tokens, exact, words):\n    near = None\n").body[0]
                prepared.body.extend(node.body[starts[0]:])
                ast.fix_missing_locations(prepared)
                definitions.append(ast.unparse(prepared))
            else:
                definitions.append(ast.unparse(node))
    target.write_text("\n\n".join(definitions) + "\n", encoding="utf-8")
    return found, sha(target.read_bytes())


def fixture(family, count, unique):
    requests = []
    def add(operation, value):
        requests.append({"version": 1, "request_id": str(len(requests)+1),
                         "operation": operation, "input": value})
    for i in range(count):
        j = i if unique else i % 16
        if family == "message":
            channel = ("telegram", "gmail", "dion", "sms")[j % 4]
            common = {"channel": channel, "account_ref": f"{channel}:{j+1}",
                      "conversation_kind": "group" if j % 3 == 0 else "direct",
                      "peer_id": str(j+101), "direction": "outgoing" if j % 2 else "incoming"}
            route = {k: "" for k in AUTHOR_FIELDS} | {k: False for k in FLAGS}
            author_route = route | {"author_name": " Фикстура café 🚀 " if j % 5 == 0 else ""}
            source_route = route | {"reply_to_msg_id": str(j+20) if j % 3 == 0 else "",
                                    "forum_topic": j % 3 == 0}
            add("message.project_author", {"author": common | {"sender": f"peer{j}",
                "sender_name": "Синтетический автор", "gmail_sender_id": f"fixture{j}@example.invalid"}, "routing": author_route})
            add("message.project_source", {"source": common | {"conversation_id": f"c{j}",
                "message_id": f"m{j}", "provider_message_id": str(j+1), "thread_id": "", "reply_to": ""},
                "routing": source_route})
        elif family == "contact":
            account, username = f"telegram:{j+1}", f"fixture_{j}"
            result = {"peer_id": str(j+101), "username": username, "name": "  Фикстура café  "}
            if j % 5 == 0:
                result["peer_id"] = "0"
            elif j % 5 == 1:
                result["account_ref"] = "telegram:other"
            elif j % 5 == 2:
                result["name"] = None
            add("contact.telegram_projection", {"account_ref": account,
                    "requested_username": username, "result": result})
        else:
            tokens = ["маяк", "архипелаг", "café"]
            tokens.append(f"q{j:04d}")
            exact = [j % 7 == 0, True, j % 3 == 0, True]
            words = sorted({"маек", "архипелок", "cafe", f"з{j:04d}"})
            add("search.fts_terms", {"tokens": tokens})
            add("search.fuzzy_score", {"tokens": tokens, "exact": exact, "words": words})
    return {"version": 1, "family": family, "requests": requests}


def run_child(argv, path, repeat, temp):
    peak_file = temp / "rss.txt"
    # GNU time reads the measured child's peak RSS, not this controller's RSS.
    env = {"PATH": os.defpath, "LC_ALL": "C.UTF-8"}
    start = time.perf_counter_ns()
    run = subprocess.run(["/usr/bin/time", "-f", "%M", "-o", str(peak_file),
                          *argv, str(path), str(repeat)], cwd=temp, env=env,
                         capture_output=True, check=True, timeout=120)
    wall_ns = time.perf_counter_ns() - start
    report = json.loads(run.stdout)
    expected = json.loads(path.read_bytes())
    if (set(report) != {"version", "family", "request_count", "repeat", "parse_ns",
                        "execute_ns", "serialize_ns", "outputs"}
            or report["version"] != 1 or report["family"] != expected["family"]
            or report["request_count"] != len(expected["requests"]) or report["repeat"] != repeat
            or len(report["outputs"]) != len(expected["requests"])
            or any(type(report[key]) is not list or len(report[key]) != repeat
                   or any(type(x) is not int or x < 0 for x in report[key])
                   for key in ("parse_ns", "execute_ns", "serialize_ns"))):
        raise ValueError("invalid report")
    for out, req in zip(report["outputs"], expected["requests"]):
        if (type(out) is not dict or out.get("request_id") != req["request_id"]
                or type(out.get("version")) is not int or out["version"] != 1
                or type(out.get("ok")) is not bool
                or set(out) != {"version", "request_id", "ok", "result" if out["ok"] else "error"}):
            raise ValueError("uncorrelated output")
    return {"wall_ns": wall_ns, "peak_rss_kib": int(peak_file.read_text().strip()),
            "output_sha256": sha(canonical(report["outputs"])), "report": report}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--source-root", type=Path, required=True)
    p.add_argument("--rust-bin", type=Path)
    p.add_argument("--self-test", action="store_true")
    p.add_argument("--rows", type=int, default=1000)
    p.add_argument("--warm-repeat", type=int, default=7)
    args = p.parse_args()
    if not sys.platform.startswith("linux") or not Path("/usr/bin/time").is_file():
        raise SystemExit("requires Linux GNU time")
    if not args.self_test and (args.rust_bin is None or not args.rust_bin.is_file()):
        raise SystemExit("provide compiled native Rust standalone binary")
    if not 1 <= args.rows <= 2048 or not 2 <= args.warm_repeat <= 100:
        raise SystemExit("invalid workload size")
    with tempfile.TemporaryDirectory(prefix="userio-standalone-") as directory:
        temp = Path(directory)
        hashes, ref_sha = prepare_reference(args.source_root, temp / "standalone_reference.py")
        revision = source_provenance(args.source_root, hashes)
        binary_sha = file_sha(args.rust_bin) if args.rust_bin else None
        print(json.dumps({"source_revision": revision, "rust_binary_sha256": binary_sha,
                          "reference_source_sha256": hashes, "extracted_reference_sha256": ref_sha}))
        py = [sys.executable, "-I", str(HERE / "standalone_core_python.py")]
        rust = [str(args.rust_bin.resolve())] if args.rust_bin else None
        count = 4 if args.self_test else args.rows
        for family in ("message", "contact", "search"):
            for unique in (False, True):
                if args.self_test:
                    for sample_unique in (False, True):
                        sample = fixture(family, 20, sample_unique)["requests"]
                        distinct = {canonical((x["operation"], x["input"])) for x in sample}
                        assert (len(distinct) == len(sample)) is sample_unique
                path = temp / f"{family}-{int(unique)}.json"
                path.write_bytes(canonical(fixture(family, count, unique)))
                if args.self_test:
                    result = run_child(py, path, 2, temp)
                    assert result["report"]["request_count"] == count * (1 if family == "contact" else 2)
                    assert all(x["ok"] for x in result["report"]["outputs"])
                    continue
                for repeat in (1, args.warm_repeat):
                    samples = {"python": [], "rust": []}
                    for i in range(3):
                        order = [("python", py), ("rust", rust)]
                        if i % 2:
                            order.reverse()
                        for name, argv in order:
                            samples[name].append(run_child(argv, path, repeat, temp))
                    all_samples = samples["python"] + samples["rust"]
                    if len({s["output_sha256"] for s in all_samples}) != 1:
                        raise AssertionError("ordered output parity mismatch")
                    print(json.dumps({"boundary": "standalone prepared pure-command process",
                        "source_revision": revision, "rust_binary_sha256": binary_sha,
                        "family": family, "workload": "unique" if unique else "repeated",
                        "fixture_sha256": sha(path.read_bytes()), "repeat": repeat,
                        "request_count": all_samples[0]["report"]["request_count"],
                        "parity_sha256": all_samples[0]["output_sha256"],
                        "samples": {name: [{"wall_ns": item["wall_ns"], "peak_rss_kib": item["peak_rss_kib"],
                            **{key: item["report"][key] for key in ("parse_ns", "execute_ns", "serialize_ns")}}
                            for item in values] for name, values in samples.items()}}))
        if binary_sha is not None and file_sha(args.rust_bin) != binary_sha:
            raise AssertionError("Rust binary changed during benchmark")
        if args.self_test:
            print("standalone Python fixture/extraction/process contract: PASS; no Rust run or performance claim")


if __name__ == "__main__":
    main()
