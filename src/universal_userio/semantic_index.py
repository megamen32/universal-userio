"""Opt-in derived semantic index over UserIO's own retained message history.

Qdrant holds vectors plus minimal scope metadata (owner, chat, message identity,
body hash) and never a second copy of the message text. Every candidate is
re-read from the live ``messages`` row and re-checked against the current owner
authorization before it is emitted, so the index can never widen access, return
deleted text, or serve a stale body. Without configuration every caller keeps
working on text alone.

Nothing here embeds or sends a message anywhere until the owner has explicitly
opted in, and the embeddings endpoint and collection are the owner's own.
"""
from __future__ import annotations

import hashlib
import http.client
import json
import math
import os
import ssl
import time
import urllib.error
import urllib.request
from dataclasses import dataclass, replace
from typing import Any, Sequence
from universal_userio.mesh_task import MeshOutcomeUnknown, MeshTaskConfig, run_task
from universal_userio.limits import Limits, decode_saved_limits, limits_from_sources
from universal_userio.rust_core_binding import CoreBindingError, evaluate_result, store_read_evaluator

CHUNK_CHARS = 1200
CHUNKS_PER_REQUEST = 8
POINT_HASH = 2048
MAX_CHUNK_ROWS = 400
# A CPU embedding backend answers a batch of eight ~1200-character chunks in
# roughly 50 seconds, which is close to the 60-second timeout this client used
# to hardcode. The timeout is a deployment knob so a slower embedding backend
# cannot abort the request and leave the indexer with a broken pipe.
EMBEDDING_TIMEOUT_SECONDS = 180


class SemanticUnavailable(RuntimeError):
    """The vector service cannot answer right now; the caller falls back to text."""

    def __init__(self, reason: str) -> None:
        self.reason = reason
        super().__init__(f"semantic search unavailable: {reason}")


@dataclass(frozen=True, slots=True)
class SemanticSettings:
    enabled: bool = False
    qdrant_url: str = ""
    qdrant_collection: str = ""
    qdrant_token: str = ""
    qdrant_ca_path: str = ""
    embedding_url: str = ""
    embedding_model: str = ""
    embedding_token: str = ""
    dimensions: int = POINT_HASH
    embedding_timeout: int = EMBEDDING_TIMEOUT_SECONDS
    limits: Limits = Limits()
    response_identity_version: str = ""
    expected_http_model: str = ""
    expected_mesh_model: str = ""

    def configured(self) -> bool:
        return bool(self.qdrant_url and self.qdrant_collection
                    and self.embedding_url and self.embedding_model)

    def public(self) -> dict[str, Any]:
        """Owner-facing view. Secrets are reported as presence, never as values."""
        return {
            "enabled": self.enabled, "qdrant_url": self.qdrant_url,
            "qdrant_collection": self.qdrant_collection,
            "embedding_url": self.embedding_url, "embedding_model": self.embedding_model,
            "dimensions": self.dimensions if self.enabled else 0,
            "embedding_timeout": self.embedding_timeout,
            "has_qdrant_key": bool(self.qdrant_token),
            "has_embedding_key": bool(self.embedding_token),
            "limits": {name: getattr(self.limits, name) for name in self.limits.__dataclass_fields__},
        }


def _truthy(value: object) -> bool:
    return str(value or "").strip().lower() in {"1", "true", "yes", "on"}


def resolve_settings(store: Any, *, user_id: str | None = None,
                     environment: dict[str, str] | None = None) -> SemanticSettings:
    """Per-user opt-in settings over the server-side default configuration.

    Empty per-user fields inherit the deployment defaults, so an operator can
    provision the endpoint once and owners only enable and scope it.
    """
    environment = dict(os.environ if environment is None else environment)
    # Deployment credentials belong to the configured owner. Another user must
    # opt in with their own service settings, including on the direct search path.
    if store._user(user_id) != store.owner().user_id:
        environment = {}
    saved = store.user_search_settings(user_id=user_id) or {}

    def pick(key: str, env_key: str) -> str:
        return str(saved.get(key) or "").strip() or environment.get(env_key, "").strip()

    try:
        dimensions = int(saved.get("dimensions") or environment.get("USERIO_SEARCH_EMBEDDING_DIMENSIONS")
                        or POINT_HASH)
    except (TypeError, ValueError):
        dimensions = POINT_HASH
    enabled = _truthy(saved.get("enabled")) if "enabled" in saved else _truthy(
        environment.get("USERIO_SEARCH_SEMANTIC_ENABLED"))
    # The timeout is not a credential, so it stays readable from the deployment
    # environment even for a user that inherits no other deployment value.
    try:
        embedding_timeout = int(
            environment.get("USERIO_SEARCH_EMBEDDING_TIMEOUT")
            or os.environ.get("USERIO_SEARCH_EMBEDDING_TIMEOUT")
            or EMBEDDING_TIMEOUT_SECONDS)
    except (TypeError, ValueError):
        embedding_timeout = EMBEDDING_TIMEOUT_SECONDS
    if embedding_timeout <= 0:
        embedding_timeout = EMBEDDING_TIMEOUT_SECONDS
    settings = SemanticSettings(
        enabled=enabled,
        qdrant_url=pick("qdrant_url", "USERIO_SEARCH_QDRANT_URL"),
        qdrant_collection=pick("qdrant_collection", "USERIO_SEARCH_QDRANT_COLLECTION"),
        qdrant_token=pick("qdrant_token", "USERIO_SEARCH_QDRANT_TOKEN"),
        qdrant_ca_path=environment.get("USERIO_SEARCH_QDRANT_CA", "").strip(),
        embedding_url=pick("embedding_url", "USERIO_SEARCH_EMBEDDING_URL"),
        embedding_model=pick("embedding_model", "USERIO_SEARCH_EMBEDDING_MODEL"),
        embedding_token=pick("embedding_token", "USERIO_SEARCH_EMBEDDING_TOKEN"),
        dimensions=dimensions if dimensions > 0 else POINT_HASH,
        embedding_timeout=embedding_timeout,
        response_identity_version=environment.get("USERIO_SEARCH_RESPONSE_IDENTITY_VERSION", "").strip(),
        expected_http_model=environment.get("USERIO_SEARCH_EXPECTED_HTTP_MODEL", "").strip(),
        expected_mesh_model=environment.get("USERIO_SEARCH_EXPECTED_MESH_MODEL", "").strip(),
        limits=limits_from_sources(
            environment,
            decode_saved_limits(saved.get("limits_json")),
            evaluator=store_read_evaluator(store),
        ),
    )
    return settings if settings.configured() else replace(settings, enabled=False)


def public_settings(store: Any, *, user_id: str | None = None) -> dict[str, Any]:
    """Show the effective connection (including inherited defaults), never keys."""
    saved = store.user_search_settings_public(user_id=user_id)
    effective = resolve_settings(store, user_id=user_id)
    if effective.configured():
        return {**saved, **effective.public()}
    return saved


# Qwen3-Embedding is an instruction-tuned retriever: the official model card
# requires the query to carry a task instruction while documents stay raw.
# Every other model keeps the query exactly as the caller wrote it.
QUERY_INSTRUCTION = "Given a query, retrieve relevant messages from a conversation history."
QUERY_INSTRUCTION_MODELS = ("qwen3-embedding",)


def instruction_query(model: str, query: str) -> str:
    """The query string this model expects, without touching the documents."""
    text = str(query or "")
    if not text.strip() or not any(marker in str(model or "").lower() for marker in QUERY_INSTRUCTION_MODELS):
        return text
    if text.lower().startswith("instruct:"):
        return text
    return f"Instruct: {QUERY_INSTRUCTION}\nQuery: {text}"


def chunk_text(body: str, size: int = CHUNK_CHARS, *, evaluator=None) -> list[str]:
    """Split on whitespace where possible; a long unbroken block is hard-cut."""
    # Preserve Python's exact whitespace/coercion contract (also used by the
    # existing body hash). Only normalized text crosses the pure ABI.
    text = " ".join(str(body or "").split())
    if evaluator is not None:
        if type(size) is not int or size <= 0:
            raise CoreBindingError()
        # A larger size cannot change an already fitting text. Keep the wire
        # bounded even for callers passing arbitrary-size Python integers.
        result = evaluate_result(evaluator, "semantic.chunk_text",
                                 {"text":text,"size":min(size,max(1,len(text)))})
        if type(result) is not dict or set(result) != {"chunks"} or type(result["chunks"]) is not list:
            raise CoreBindingError()
        chunks = result["chunks"]
        cursor = 0
        for chunk in chunks:
            # Stable vector slots require the exact original cut, not just
            # contiguous text. Check boundaries against the original string
            # (no repeated suffix copies) before any embedding/upsert effect.
            end = len(text)
            if end - cursor > size:
                end = text.rfind(" ", cursor, cursor + size)
                if end < cursor + size // 2:
                    end = cursor + size
            if (type(chunk) is not str or not chunk or len(chunk) != end - cursor
                    or not text.startswith(chunk,cursor)):
                raise CoreBindingError()
            cursor = end
            if cursor < len(text) and text[cursor] == " ":
                cursor += 1
        if cursor != len(text):
            raise CoreBindingError()
        return chunks
    if not text:
        return []
    # REMOVE_AFTER 2027-04-30: retire the duplicate Python chunk partition
    # after compiled semantic worker parity, without changing indexed identities.
    chunks: list[str] = []
    while len(text) > size:
        cut = text.rfind(" ", 0, size)
        if cut < size // 2:
            cut = size
        chunks.append(text[:cut].strip())
        text = text[cut:].strip()
    if text:
        chunks.append(text)
    return chunks


def body_hash(body: str) -> str:
    return hashlib.sha256(" ".join(str(body or "").split()).encode("utf-8")).hexdigest()


def point_id(user_id: str, message_rowid: int, chunk: int) -> int:
    """Stable point id: the same message always maps to the same vector slot."""
    digest = hashlib.blake2b(
        f"{user_id}\0{int(message_rowid)}\0{int(chunk)}".encode(), digest_size=8).digest()
    return int.from_bytes(digest, "big") >> 1


def _ssl_context(ca_path: str) -> ssl.SSLContext | None:
    return ssl.create_default_context(cafile=ca_path) if ca_path and os.path.exists(ca_path) else None


def _decode_qdrant_response(response: Any) -> dict[str, Any]:
    """Parse the same bounded JSON envelope for successful and missing requests."""
    try:
        raw = response.read(8_000_001)
    except (OSError, http.client.HTTPException):
        raise SemanticUnavailable("qdrant unreachable") from None
    if len(raw) > 8_000_000:
        raise SemanticUnavailable("qdrant response exceeds limit")
    try:
        decoded = json.loads(raw)
    except (ValueError, RecursionError):
        raise SemanticUnavailable("invalid qdrant response") from None
    if not isinstance(decoded, dict) or not decoded:
        raise SemanticUnavailable("invalid qdrant response")
    return decoded


def qdrant_request(settings: SemanticSettings, method: str, path: str,
                   body: Any = None, *, timeout: int = 30) -> Any:
    """Return the actual accepted HTTP status and bounded Qdrant JSON object."""
    url = settings.qdrant_url.rstrip("/") + path
    data = None if body is None else json.dumps(body, ensure_ascii=False).encode()
    headers = {"Content-Type": "application/json"}
    if settings.qdrant_token:
        headers["api-key"] = settings.qdrant_token
    request = urllib.request.Request(url, data=data, method=method, headers=headers)
    context = _ssl_context(settings.qdrant_ca_path) if url.startswith("https://") else None
    try:
        with urllib.request.urlopen(request, timeout=timeout, context=context) as response:  # noqa: S310
            status = response.getcode()
            if status not in (200, 201):
                raise SemanticUnavailable(f"qdrant http {status}")
            return status, _decode_qdrant_response(response)
    except urllib.error.HTTPError as error:
        with error:
            if error.code == 404:
                return 404, _decode_qdrant_response(error)
            raise SemanticUnavailable(f"qdrant http {error.code}") from None
    except (OSError, http.client.HTTPException) as error:
        raise SemanticUnavailable("qdrant unreachable") from error


def confirm_vector_write(status: int, receipt: Any) -> None:
    """Advance only after the Qdrant wait=true completed operation receipt."""
    result = receipt.get("result") if isinstance(receipt, dict) else None
    if (status not in (200, 201) or not isinstance(receipt, dict)
            or receipt.get("status") != "ok"
            or not isinstance(result, dict) or result.get("status") != "completed"):
        raise SemanticUnavailable("qdrant write not confirmed")


def embeddings_endpoint(base_url: str) -> str:
    """Normalise an OpenAI-compatible base URL to its embeddings path.

    Owners configure what their endpoint documents: the bare origin, the
    standard ``/v1`` base, or the full embeddings path. All three must work, and
    none may produce a doubled ``/v1/v1``.
    """
    base = str(base_url or "").strip().rstrip("/")
    if base.endswith("/embeddings"):
        return base
    if base.endswith("/v1"):
        return base + "/embeddings"
    return base + "/v1/embeddings"


def expected_response_model(settings: SemanticSettings, transport: str) -> str | None:
    """An operator-enabled version pins response identity separately per transport."""
    if not settings.response_identity_version:
        return None
    if settings.response_identity_version != "v1":
        raise SemanticUnavailable("unsupported embedding response identity version")
    expected = settings.expected_mesh_model if transport == "mesh" else settings.expected_http_model
    if not expected:
        raise SemanticUnavailable("embedding response identity pin missing for selected transport")
    return expected


def embed(settings: SemanticSettings, texts: Sequence[str], *, timeout: int | None = None) -> list[list[float]]:
    if not texts:
        return []
    request_timeout = settings.embedding_timeout if timeout is None else timeout
    url = embeddings_endpoint(settings.embedding_url)
    payload = {"model": settings.embedding_model, "input": list(texts)}
    mesh_socket = os.environ.get("USERIO_MESH_CORE_SOCKET")
    if mesh_socket:
        expected = expected_response_model(settings, "mesh")
        try:
            remote = run_task(MeshTaskConfig(mesh_socket), "embed:" + settings.embedding_model,
                              json.dumps({"input": list(texts)}, ensure_ascii=False,
                                         separators=(",", ":")).encode(), settings.limits.embedding_deadline_seconds,
                              request_timeout)
        except MeshOutcomeUnknown as error:
            raise SemanticUnavailable(str(error)) from error
        if remote is not None:
            try:
                data = json.loads(remote.result)
            except (TypeError, ValueError):
                data = None
            if isinstance(data, dict):
                return _vectors_from_response(data, texts, settings.dimensions, expected_model=expected)
            raise SemanticUnavailable(f'invalid mesh embedding result: {remote.task_id}')
    expected = expected_response_model(settings, "http")
    request = urllib.request.Request(
        url, data=json.dumps(payload, ensure_ascii=False).encode(), method="POST",
        headers={"Content-Type": "application/json",
                 **({"Authorization": "Bearer " + settings.embedding_token} if settings.embedding_token else {})})
    try:
        with urllib.request.urlopen(request, timeout=request_timeout) as response:  # noqa: S310
            data = json.loads(response.read(32_000_001))
    except urllib.error.HTTPError as error:
        error.read()
        raise SemanticUnavailable(f"embeddings http {error.code}") from None
    except (OSError, urllib.error.URLError, ValueError) as error:
        raise SemanticUnavailable("embeddings unreachable") from error
    return _vectors_from_response(data, texts, settings.dimensions, expected_model=expected)


def _vectors_from_response(data: dict[str, Any], texts: Sequence[str], dimensions: int, *,
                           expected_model: str | None = None) -> list[list[float]]:
    if expected_model is not None and (not isinstance(data, dict) or data.get("model") != expected_model):
        raise SemanticUnavailable("embedding response identity mismatch")
    rows = sorted(data.get("data") or [], key=lambda row: int(row.get("index", 0)))
    if len(rows) != len(texts):
        raise SemanticUnavailable("embeddings returned an incomplete batch")
    vectors: list[list[float]] = []
    for row in rows:
        vector = [float(value) for value in (row.get("embedding") or [])
                  if isinstance(value, (int, float))]
        if len(vector) != dimensions:
            raise SemanticUnavailable("embeddings dimension mismatch")
        norm = math.sqrt(sum(value * value for value in vector))
        vectors.append([value / norm for value in vector] if norm else [0.0] * dimensions)
    return vectors


# --- durable derived state -------------------------------------------------


def initialize(store: Any) -> None:
    """Idempotent derived-state schema. Safe to call on every start."""
    with store._lock:
        store._connection.executescript('''
        CREATE TABLE IF NOT EXISTS search_vector_state (
            message_rowid INTEGER PRIMARY KEY, user_id TEXT NOT NULL,
            conversation_id TEXT NOT NULL, message_id TEXT NOT NULL,
            body_sha256 TEXT NOT NULL, chunks INTEGER NOT NULL DEFAULT 0,
            state TEXT NOT NULL DEFAULT 'pending', error TEXT NOT NULL DEFAULT '',
            updated_at REAL NOT NULL DEFAULT 0);
        CREATE INDEX IF NOT EXISTS search_vector_state_state
            ON search_vector_state(state,message_rowid);
        CREATE TABLE IF NOT EXISTS search_vector_queue (
            message_rowid INTEGER PRIMARY KEY, operation TEXT NOT NULL DEFAULT 'upsert',
            created_at REAL NOT NULL DEFAULT 0);
        CREATE INDEX IF NOT EXISTS search_vector_queue_created
            ON search_vector_queue(created_at,message_rowid);
        CREATE TABLE IF NOT EXISTS search_vector_meta (
            name TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at REAL NOT NULL);
        CREATE TABLE IF NOT EXISTS search_vector_namespace_v2 (
            user_id TEXT NOT NULL, fingerprint TEXT NOT NULL, collection TEXT NOT NULL,
            checkpoint INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(user_id,fingerprint), UNIQUE(user_id,collection));
        CREATE TABLE IF NOT EXISTS search_vector_active_v2 (
            user_id TEXT PRIMARY KEY, fingerprint TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS search_vector_state_v2 (
            user_id TEXT NOT NULL, fingerprint TEXT NOT NULL, message_rowid INTEGER NOT NULL,
            conversation_id TEXT NOT NULL, message_id TEXT NOT NULL,
            body_sha256 TEXT NOT NULL, chunks INTEGER NOT NULL DEFAULT 0,
            state TEXT NOT NULL DEFAULT 'pending', error TEXT NOT NULL DEFAULT '',
            updated_at REAL NOT NULL DEFAULT 0,
            PRIMARY KEY(user_id,fingerprint,message_rowid));
        CREATE INDEX IF NOT EXISTS search_vector_state_v2_status
            ON search_vector_state_v2(user_id,fingerprint,state,message_rowid);
        CREATE TABLE IF NOT EXISTS search_vector_queue_v2 (
            user_id TEXT NOT NULL, fingerprint TEXT NOT NULL, message_rowid INTEGER NOT NULL,
            operation TEXT NOT NULL DEFAULT 'upsert', created_at REAL NOT NULL DEFAULT 0,
            revision INTEGER NOT NULL DEFAULT 1,
            PRIMARY KEY(user_id,fingerprint,message_rowid));
        CREATE INDEX IF NOT EXISTS search_vector_queue_v2_created
            ON search_vector_queue_v2(user_id,fingerprint,created_at,message_rowid);
    ''')


def attach_triggers(store: Any) -> None:
    """Keep the derived index in step with ingress, edits and deletions.

    The queue is only a hint: the worker re-reads the live row, so a stale or
    duplicated hint can never publish text the source no longer holds.
    """
    db = store._connection
    if not db.execute("SELECT 1 FROM sqlite_master WHERE name='search_vector_queue_insert'").fetchone():
        db.execute('''CREATE TRIGGER search_vector_queue_insert AFTER INSERT ON messages BEGIN
            INSERT INTO search_vector_queue(message_rowid,operation,created_at)
            VALUES(new.rowid,'upsert',CAST(strftime('%s','now') AS REAL))
            ON CONFLICT(message_rowid) DO NOTHING; END''')
        db.execute('''CREATE TRIGGER search_vector_queue_update AFTER UPDATE OF body,deleted_at,conversation_id
            ON messages BEGIN
            INSERT INTO search_vector_queue(message_rowid,operation,created_at)
            VALUES(new.rowid,CASE WHEN new.deleted_at IS NOT NULL THEN 'delete' ELSE 'upsert' END,
              CAST(strftime('%s','now') AS REAL))
            ON CONFLICT(message_rowid) DO UPDATE
            SET operation=excluded.operation,created_at=excluded.created_at; END''')
        db.execute('''CREATE TRIGGER search_vector_queue_delete AFTER DELETE ON messages BEGIN
            INSERT INTO search_vector_queue(message_rowid,operation,created_at)
            VALUES(old.rowid,'delete',CAST(strftime('%s','now') AS REAL))
            ON CONFLICT(message_rowid) DO NOTHING; END''')
    # REMOVE_AFTER 2027-03-31: the single-index tables search_vector_state, search_vector_queue and the
    # fingerprint/checkpoint rows of search_vector_meta, their three triggers above and their import in
    # ensure_fingerprint. They are kept for the way back to the index used before the per-configuration state.
    # Fan out edits to only the bounded, already known scopes of the owner.
    for event, update in (
        ("insert", "AFTER INSERT ON messages"),
        ("update", "AFTER UPDATE OF body,deleted_at,conversation_id ON messages"),
        ("delete", "AFTER DELETE ON messages"),
    ):
        row = "old" if event == "delete" else "new"
        operation = "'delete'" if event == "delete" else (
            "CASE WHEN new.deleted_at IS NOT NULL THEN 'delete' ELSE 'upsert' END")
        db.execute(f"""CREATE TRIGGER IF NOT EXISTS search_vector_queue_v2_{event}
            {update} BEGIN
            INSERT INTO search_vector_queue_v2(user_id,fingerprint,message_rowid,operation,created_at,revision)
            SELECT user_id,fingerprint,{row}.rowid,{operation},
                   CAST(strftime('%s','now') AS REAL),1 FROM search_vector_namespace_v2
            WHERE user_id={row}.user_id
            ON CONFLICT(user_id,fingerprint,message_rowid) DO UPDATE SET
            operation=excluded.operation,created_at=excluded.created_at,revision=revision+1;
            END""")
    db.execute("""CREATE TRIGGER IF NOT EXISTS search_vector_queue_v2_owner
        AFTER UPDATE OF user_id ON messages WHEN old.user_id != new.user_id BEGIN
        INSERT INTO search_vector_queue_v2(user_id,fingerprint,message_rowid,operation,created_at,revision)
        SELECT user_id,fingerprint,old.rowid,'delete',CAST(strftime('%s','now') AS REAL),1
        FROM search_vector_namespace_v2 WHERE user_id=old.user_id
        ON CONFLICT(user_id,fingerprint,message_rowid) DO UPDATE SET
            operation='delete',created_at=excluded.created_at,revision=revision+1;
        INSERT INTO search_vector_queue_v2(user_id,fingerprint,message_rowid,operation,created_at,revision)
        SELECT user_id,fingerprint,new.rowid,CASE WHEN new.deleted_at IS NOT NULL THEN 'delete' ELSE 'upsert' END,
               CAST(strftime('%s','now') AS REAL),1 FROM search_vector_namespace_v2 WHERE user_id=new.user_id
        ON CONFLICT(user_id,fingerprint,message_rowid) DO UPDATE SET
            operation=excluded.operation,created_at=excluded.created_at,revision=revision+1;
        END""")


def meta(store: Any, name: str, default: str = "") -> str:
    from .store_reads import read_one
    row = read_one(store, "SELECT value FROM search_vector_meta WHERE name=?", (name,))
    return str(row["value"]) if row else default


def set_meta(store: Any, name: str, value: str) -> None:
    with store._lock:
        store._connection.execute(
            "INSERT INTO search_vector_meta(name,value,updated_at) VALUES(?,?,?)"
            " ON CONFLICT(name) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
            (name, str(value), time.time()))


def status(store: Any, *, user_id: str | None = None,
           conversation_ids: Sequence[str] = (), settings: SemanticSettings | None = None) -> dict[str, Any]:
    """Index readiness. With conversation_ids the numbers describe that scope."""
    uid = store._user(user_id)
    with store._lock:
        fingerprint = config_fingerprint(settings or resolve_settings(store, user_id=uid))
    scope = [str(value).strip() for value in conversation_ids if str(value).strip()][:100]
    with store._read_connection() as db:
        return _status_from_db(store, db, uid, fingerprint, scope)


def _status_from_db(store: Any, db: Any, uid: str, fingerprint: str,
                    scope: Sequence[str]) -> dict[str, Any]:
    clause = " AND conversation_id IN (%s)" % ",".join("?" * len(scope)) if scope else ""
    scope_args: list[Any] = [*scope]
    live = db.execute(
        "SELECT COUNT(*) FROM messages WHERE user_id=? AND deleted_at IS NULL"
        " AND length(trim(coalesce(body,'')))>0" + clause, (uid, *scope_args)).fetchone()[0]
    indexed = db.execute(
        "SELECT COUNT(*) FROM search_vector_state_v2 WHERE user_id=? AND fingerprint=? AND state='indexed'" + clause,
        (uid, fingerprint, *scope_args)).fetchone()[0]
    chunks = db.execute(
        "SELECT COALESCE(SUM(chunks),0) FROM search_vector_state_v2 WHERE user_id=? AND fingerprint=? AND state='indexed'"
        + clause, (uid, fingerprint, *scope_args)).fetchone()[0]
    pending = db.execute(
        "SELECT COUNT(*) FROM search_vector_queue_v2 q LEFT JOIN messages m "
        "ON m.rowid=q.message_rowid AND m.user_id=q.user_id"
        " LEFT JOIN search_vector_state_v2 s ON s.message_rowid=q.message_rowid "
        "AND s.user_id=q.user_id AND s.fingerprint=q.fingerprint"
        " WHERE q.user_id=? AND q.fingerprint=?" + clause.replace("conversation_id", "COALESCE(m.conversation_id,s.conversation_id)"),
        (uid, fingerprint, *scope_args)).fetchone()[0]
    errors = db.execute(
        "SELECT COUNT(*) FROM search_vector_state_v2 WHERE user_id=? AND fingerprint=? AND state='error'" + clause,
        (uid, fingerprint, *scope_args)).fetchone()[0]
    partial = db.execute(
        "SELECT COUNT(*) FROM search_vector_state_v2 WHERE user_id=? AND fingerprint=? AND state='partial'" + clause,
        (uid, fingerprint, *scope_args)).fetchone()[0]
    return {"checkpoint": scope_checkpoint(store, uid, fingerprint),
            "max_rowid": int(db.execute("SELECT COALESCE(MAX(rowid),0) FROM messages WHERE user_id=?",
                                        (uid,)).fetchone()[0]),
            "live_messages": int(live), "indexed_messages": int(indexed),
            "indexed_chunks": int(chunks), "pending": int(pending), "errors": int(errors),
            "partial": int(partial), "scope_conversations": len(scope),
            "coverage_ratio": round(int(indexed) / int(live), 4) if live else 0.0,
            "complete": bool(live) and int(indexed) >= int(live) and int(pending) == 0
            and int(partial) == 0 and int(errors) == 0}


def _write_state(store: Any, uid: str, fingerprint: str, row: Any, chunks: int, digest: str, state: str,
                 error: str = "") -> None:
    from .store_reads import read_one, write
    rowid = int(row["rowid"])
    current = read_one(store,
        "SELECT user_id,conversation_id,message_id,body_sha256,chunks,state,error "
        "FROM search_vector_state_v2 WHERE user_id=? AND fingerprint=? AND message_rowid=?",
        (uid, fingerprint, rowid))
    if (current is not None
            and str(current["user_id"]) == uid
            and str(current["conversation_id"]) == str(row["conversation_id"])
            and str(current["message_id"]) == str(row["message_id"])
            and str(current["body_sha256"]) == digest
            and int(current["chunks"]) == int(chunks)
            and str(current["state"]) == state
            and str(current["error"]) == error):
        return
    write(store,
        "INSERT INTO search_vector_state_v2(message_rowid,user_id,fingerprint,conversation_id,message_id,"
        "body_sha256,chunks,state,error,updated_at) VALUES(?,?,?,?,?,?,?,?,?,?)"
        " ON CONFLICT(user_id,fingerprint,message_rowid) DO UPDATE SET conversation_id=excluded.conversation_id,"
        "message_id=excluded.message_id,body_sha256=excluded.body_sha256,chunks=excluded.chunks,"
        "state=excluded.state,error=excluded.error,updated_at=excluded.updated_at",
        (rowid, uid, fingerprint, str(row["conversation_id"]), str(row["message_id"]),
         digest, int(chunks), state, error, time.time()))


def index_rows(store: Any, settings: SemanticSettings, rows: Sequence[Any], *, uid: str,
               deadline: float | None = None, advance: bool = False) -> dict[str, int]:
    """Embed and upsert a bounded list of message rows.

    Every embedding request carries at most ``CHUNKS_PER_REQUEST`` chunks, so a
    single very large message cannot produce an unbounded request: its chunks
    simply continue in the next bounded slice. Chunk writes go through stable
    point ids, so a repeated run after an interruption overwrites the same slots
    instead of duplicating them. The checkpoint advances only over rows whose
    chunks are completely written, so an outage or a cancelled run resumes at
    the first unfinished row instead of skipping it forever.
    """
    from .store_reads import commit, read_one, write
    fingerprint = config_fingerprint(settings)
    hints: dict[int, int] = {}
    plan: list[tuple[Any, int, str, str, int]] = []
    already_written: dict[int, int] = {}
    evaluator = store_read_evaluator(store)
    for row in rows:
        chunks = chunk_text(row["body"], evaluator=evaluator)
        digest = body_hash(row["body"])
        total = len(chunks)
        if not total:
            continue
        rowid = int(row["rowid"])
        hint = read_one(store, "SELECT revision FROM search_vector_queue_v2 WHERE user_id=? "
                        "AND fingerprint=? AND message_rowid=? AND operation='upsert'",
                        (uid, fingerprint, rowid))
        if hint is not None:
            hints[rowid] = int(hint["revision"])
        # A message that did not fit into an earlier slice keeps its place:
        # the chunks already written are not embedded a second time, so a
        # message larger than one slice still finishes instead of restarting
        # from its first chunk on every slice. An edited body starts over,
        # because its stored digest no longer matches.
        already = 0
        prior = read_one(store,
            "SELECT chunks, body_sha256, state FROM search_vector_state_v2 WHERE user_id=? AND fingerprint=? AND message_rowid=?",
            (uid, fingerprint, rowid))
        if (prior is not None and str(prior["state"]) == "partial"
                and str(prior["body_sha256"] or "") == digest):
            already = max(0, min(int(prior["chunks"] or 0), total))
        already_written[rowid] = already
        plan.extend((row, index, chunk, digest, total)
                    for index, chunk in enumerate(chunks) if index >= already)
    if not plan and not already_written:
        return {"indexed": 0, "chunks": 0, "failed": 0, "partial": 0, "complete_through": 0, "stopped": 0}
    written: dict[int, int] = dict(already_written)
    totals: dict[int, int] = {}
    failing: dict[int, str] = {}
    indexed = chunk_count = partial = 0
    highest_complete = 0
    stopped = False
    for start in range(0, len(plan), CHUNKS_PER_REQUEST):
        if deadline is not None and time.monotonic() >= deadline:
            stopped = True
            break
        batch = plan[start:start + CHUNKS_PER_REQUEST]
        try:
            vectors = embed(settings, [item[2] for item in batch])
            acknowledged, receipt = qdrant_request(
                settings, "PUT", f"/collections/{settings.qdrant_collection}/points?wait=true",
                {"points": [{"id": point_id(uid, int(item[0]["rowid"]), item[1]), "vector": list(vector),
                             "payload": {"user_id": uid,
                                         "conversation_id": str(item[0]["conversation_id"]),
                                         "message_rowid": int(item[0]["rowid"]),
                                         "message_id": str(item[0]["message_id"]),
                                         "body_sha256": item[3], "chunk": item[1]}}
                            for item, vector in zip(batch, vectors)]}, timeout=60)
            confirm_vector_write(acknowledged, receipt)
        except SemanticUnavailable as error:
            for item in batch:
                failing[int(item[0]["rowid"])] = error.reason
            stopped = True
            break
        for item in batch:
            rowid = int(item[0]["rowid"])
            written[rowid] = written.get(rowid, 0) + 1
            totals[rowid] = item[4]
            chunk_count += 1
    for row in rows:
        rowid = int(row["rowid"])
        digest = body_hash(row["body"])
        if rowid in failing:
            _write_state(store, uid, fingerprint, row, written.get(rowid, 0), digest, "error", failing[rowid])
            continue
        count = written.get(rowid, 0)
        if count and count < totals.get(rowid, 0):
            _write_state(store, uid, fingerprint, row, count, digest, "partial",
                         "chunk budget reached before this message was complete")
            partial += 1
            continue
        if count:
            _write_state(store, uid, fingerprint, row, count, digest, "indexed")
            indexed += 1
            highest_complete = max(highest_complete, rowid)
    if advance:
        contiguous = scope_checkpoint(store, uid, fingerprint)
        for row in rows:
            rowid = int(row["rowid"])
            indexed_row = read_one(store, "SELECT state,body_sha256 FROM search_vector_state_v2 "
                                   "WHERE user_id=? AND fingerprint=? AND message_rowid=?",
                                   (uid, fingerprint, rowid))
            if indexed_row is None or indexed_row["state"] != "indexed" or indexed_row["body_sha256"] != body_hash(row["body"]):
                break
            contiguous = max(contiguous, rowid)
        write(store, "UPDATE search_vector_namespace_v2 SET checkpoint=max(checkpoint,?) "
              "WHERE user_id=? AND fingerprint=?", (contiguous, uid, fingerprint))
    # Consume only hints this write is newer than, so an edit that arrived while
    # we were embedding stays queued instead of being silently dropped.
    for row in rows:
        rowid = int(row["rowid"])
        state = read_one(store, "SELECT state,body_sha256,conversation_id,message_id FROM search_vector_state_v2 WHERE user_id=? "
                         "AND fingerprint=? AND message_rowid=?", (uid, fingerprint, rowid))
        if state is None or str(state["state"]) != "indexed":
            continue
        if rowid not in hints:
            continue
        # An edit can arrive while the embedding call is in flight. Consume
        # only the exact observed hint and still-matching live body.
        live = read_one(store, "SELECT body,user_id,deleted_at,conversation_id,message_id FROM messages WHERE rowid=?", (rowid,))
        if (live is None or live["user_id"] != uid or live["deleted_at"] is not None
                or body_hash(live["body"]) != state["body_sha256"]
                or live["conversation_id"] != state["conversation_id"]
                or live["message_id"] != state["message_id"]):
            continue
        write(store, "DELETE FROM search_vector_queue_v2 WHERE user_id=? AND fingerprint=? "
              "AND message_rowid=? AND operation='upsert' AND revision=?",
              (uid, fingerprint, rowid, hints[rowid]))
    commit(store)
    return {"indexed": indexed, "chunks": chunk_count, "failed": len(failing), "partial": partial,
            "complete_through": highest_complete, "stopped": 1 if stopped else 0}



def backfill_step(store: Any, settings: SemanticSettings, *, user_id: str | None = None,
                  limit: int = 200, deadline: float | None = None,
                  priority_conversation_ids: Sequence[str] = ()) -> dict[str, int]:
    """One bounded, resumable slice of the initial history index.

    The owner's declared priority conversations are served first so their
    answers become useful long before the whole archive is covered; the rest of
    the retained history follows in rowid order from the same checkpoint.
    """
    uid = store._user(user_id)
    fingerprint = ensure_namespace(store, uid, settings)
    checkpoint = scope_checkpoint(store, uid, fingerprint)
    priority = [str(value).strip() for value in priority_conversation_ids if str(value).strip()][:100]
    limit = max(1, min(int(limit), MAX_CHUNK_ROWS))
    done = 0
    result = {"indexed": 0, "chunks": 0, "failed": 0, "partial": 0, "stopped": 0}
    if priority:
        placeholders = ",".join("?" * len(priority))
        with store._read_connection() as db:
            rows = db.execute(
                f"SELECT rowid,conversation_id,message_id,body FROM messages"
                f" WHERE user_id=? AND deleted_at IS NULL AND length(trim(coalesce(body,'')))>0"
                f" AND conversation_id IN ({placeholders})"
                f" AND rowid NOT IN (SELECT message_rowid FROM search_vector_state_v2 "
                f"WHERE user_id=? AND fingerprint=? AND state='indexed')"
                f" ORDER BY rowid LIMIT ?", (uid, *priority, uid, fingerprint, limit)).fetchall()
        if rows:
            result = index_rows(store, settings, rows, uid=uid, deadline=deadline)
            done += result["indexed"]
    remaining = max(0, limit - done)
    if remaining:
        with store._read_connection() as db:
            rows = db.execute(
                "SELECT rowid,conversation_id,message_id,body FROM messages"
                " WHERE rowid>? AND user_id=? AND deleted_at IS NULL"
                " AND length(trim(coalesce(body,'')))>0 ORDER BY rowid LIMIT ?",
                (checkpoint, uid, remaining)).fetchall()
        tail = index_rows(store, settings, rows, uid=uid, deadline=deadline, advance=True)
        result = {**tail, "indexed": result["indexed"] + tail["indexed"],
                  "chunks": result["chunks"] + tail["chunks"],
                  "failed": result["failed"] + tail["failed"],
                  "partial": result["partial"] + tail["partial"]}
    else:
        result = {"indexed": 0, "chunks": 0, "failed": 0, "partial": 0, "stopped": 0}
    result["priority_indexed"] = done
    return result


def drain_queue(store: Any, settings: SemanticSettings, *, user_id: str | None = None,
                limit: int = 200, deadline: float | None = None) -> dict[str, int]:
    """Apply ingress, edits and deletions recorded since the last pass.

    Only hints that were really applied leave the queue. A failed, partial or
    untouched row keeps its hint, so an outage or a cancelled step resumes with
    the work still owed instead of losing it.
    """
    uid = store._user(user_id)
    fingerprint = ensure_namespace(store, uid, settings)
    from .store_reads import commit, read_all, read_one, write
    pending = read_all(store,
        "SELECT q.message_rowid AS rowid,q.operation,q.revision,m.rowid AS live_rowid,"
        "m.conversation_id,m.message_id,m.body,m.deleted_at"
        " FROM search_vector_queue_v2 q LEFT JOIN messages m ON m.rowid=q.message_rowid AND m.user_id=q.user_id"
        " WHERE q.user_id=? AND q.fingerprint=? ORDER BY q.created_at,q.message_rowid LIMIT ?",
        (uid, fingerprint, max(1, min(int(limit), MAX_CHUNK_ROWS))))
    upserts = [row for row in pending if row["operation"] == "upsert"
               and row["live_rowid"] and row["deleted_at"] is None and row["body"]]
    result = index_rows(store, settings, upserts, uid=uid, deadline=deadline)
    upsert_ids = {int(row["rowid"]) for row in upserts}
    deleted = applied = 0
    for row in pending:
        rowid = int(row["rowid"])
        key = (uid, fingerprint, rowid)
        hint = read_one(store, "SELECT revision FROM search_vector_queue_v2 WHERE user_id=? AND fingerprint=? "
                        "AND message_rowid=?", key)
        if rowid in upsert_ids:
            if hint is None:
                applied += 1
            elif int(hint["revision"]) == int(row["revision"]):
                write(store, "UPDATE search_vector_queue_v2 SET created_at=0 WHERE user_id=? "
                      "AND fingerprint=? AND message_rowid=? AND revision=?", (*key, row["revision"]))
            continue
        if hint is None or int(hint["revision"]) != int(row["revision"]):
            continue
        state = read_one(store, "SELECT chunks FROM search_vector_state_v2 WHERE user_id=? AND fingerprint=? "
                         "AND message_rowid=?", key)
        count = int(state["chunks"]) if state else 0
        if count:
            acknowledged, receipt = qdrant_request(settings, "POST",
                           f"/collections/{settings.qdrant_collection}/points/delete?wait=true",
                           {"points": [point_id(uid, rowid, index) for index in range(count)]}, timeout=60)
            confirm_vector_write(acknowledged, receipt)
        with store._lock:
            store._connection.execute("DELETE FROM search_vector_state_v2 WHERE user_id=? AND fingerprint=? "
                                      "AND message_rowid=?", key)
            store._connection.execute("DELETE FROM search_vector_queue_v2 WHERE user_id=? AND fingerprint=? "
                                      "AND message_rowid=? AND revision=?", (*key, row["revision"]))
        deleted += 1
    commit(store)
    return {**result, "deleted": deleted, "deferred": len(upserts) - applied}


def search(store: Any, settings: SemanticSettings, query: str, *, user_id: str | None = None,
           conversation_ids: Sequence[str] = (), limit: int = 50) -> list[dict[str, Any]]:
    """Return candidate message identities with their best score.

    Only identity comes from the index; the body and its authorization are read
    again from the live message row by the caller before anything is emitted.
    """
    uid = store._user(user_id)
    require_search_namespace(store, uid, settings)
    vector = embed(settings, [instruction_query(settings.embedding_model, query)])[0]
    must: list[dict[str, Any]] = [{"key": "user_id", "match": {"value": uid}}]
    if conversation_ids:
        must.append({"key": "conversation_id", "match": {"any": list(conversation_ids)}})
    http_status, result = qdrant_request(settings, "POST",
                               f"/collections/{settings.qdrant_collection}/points/search",
                               {"vector": vector, "limit": max(1, min(int(limit), 200)),
                                "with_payload": True, "filter": {"must": must}}, timeout=45)
    if http_status != 200:
        raise SemanticUnavailable(f"qdrant http {http_status}")
    hits: dict[int, dict[str, Any]] = {}
    candidates = result.get("result")
    if result.get("status") != "ok" or not isinstance(candidates, list):
        raise SemanticUnavailable("invalid qdrant search response")
    for item in candidates:
        if not isinstance(item, dict) or not isinstance(item.get("payload"), dict):
            raise SemanticUnavailable("invalid qdrant search response")
        payload = item["payload"]
        value = item.get("score")
        try:
            if type(value) not in (int, float) or not math.isfinite(value):
                raise ValueError("invalid score")
            score = float(value)
        except (TypeError, ValueError, OverflowError):
            raise SemanticUnavailable("invalid qdrant search response") from None
        try:
            rowid = int(payload.get("message_rowid"))
        except (TypeError, ValueError, OverflowError):
            continue
        if rowid not in hits or score > hits[rowid]["score"]:
            hits[rowid] = {"message_rowid": rowid, "score": score,
                           "message_id": str(payload.get("message_id") or ""),
                           "conversation_id": str(payload.get("conversation_id") or ""),
                           "body_sha256": str(payload.get("body_sha256") or "")}
    return sorted(hits.values(), key=lambda hit: -hit["score"])


def ensure_collection(settings: SemanticSettings) -> dict[str, Any]:
    """Make the owner's own configured collection usable, within a finite budget.

    A collection-scoped token may create nothing: when it cannot, the caller
    receives an actionable message instead of a silent index that never fills.
    An existing collection whose contract differs is reported, never modified or
    removed.
    """
    expected_response_model(settings, "mesh" if os.environ.get("USERIO_MESH_CORE_SOCKET") else "http")
    collection = f"/collections/{settings.qdrant_collection}"
    try:
        status, existing = qdrant_request(settings, "GET", collection, timeout=15)
    except SemanticUnavailable as error:
        raise SemanticUnavailable(f"{error.reason}; check the collection URL and key") from None
    if status == 404:
        try:
            created, _ = qdrant_request(settings, "PUT", collection, {
                "vectors": {"size": settings.dimensions, "distance": "Cosine", "on_disk": True},
                "hnsw_config": {"on_disk": True}, "on_disk_payload": True}, timeout=30)
        except SemanticUnavailable as error:
            raise SemanticUnavailable(
                f"collection {settings.qdrant_collection} does not exist and this key cannot "
                f"create it ({error.reason}); create that exact collection or grant create on it"
            ) from None
        if created not in (200, 201):
            raise SemanticUnavailable(
                f"collection {settings.qdrant_collection} was refused ({created}); "
                "create that exact collection or grant create on it")
        status, existing = qdrant_request(settings, "GET", collection, timeout=15)
        if status != 200:
            raise SemanticUnavailable("collection was created but is not readable")
    if status != 200:
        raise SemanticUnavailable(f"collection {settings.qdrant_collection} is not readable")
    info = existing.get("result") or {}
    vectors = (info.get("config") or {}).get("params", {}).get("vectors") or {}
    if int(vectors.get("size") or 0) != settings.dimensions:
        raise SemanticUnavailable(
            f"collection {settings.qdrant_collection} has {vectors.get('size')} dimensions but the "
            f"configured embedding model produces {settings.dimensions}; point the settings at a "
            "matching collection instead of changing this one")
    for field in ("user_id", "conversation_id"):
        qdrant_request(settings, "PUT", f"{collection}/index?wait=true",
                       {"field_name": field, "field_schema": "keyword"}, timeout=30)
    points = info.get("points_count")
    return {"collection": settings.qdrant_collection, "dimensions": settings.dimensions,
            "points": int(points or 0), "empty_verified": type(points) is int and points == 0}


def config_fingerprint(settings: SemanticSettings) -> str:
    """Identity of the index configuration, without any secret.

    Changing the endpoint, collection or model invalidates the derived index;
    enabling it, adding a key or editing the priority list does not.
    """
    material = "\\0".join([settings.qdrant_url, settings.qdrant_collection,
                           settings.embedding_url, settings.embedding_model,
                           str(settings.dimensions)])
    if settings.response_identity_version:
        material += "\\0response-identity:" + json.dumps([settings.response_identity_version,
            settings.expected_http_model, settings.expected_mesh_model], ensure_ascii=False, separators=(",", ":"))
    return hashlib.sha256(material.encode()).hexdigest()[:32]


MAX_FINGERPRINTS_PER_OWNER = 4


def scope_checkpoint(store: Any, uid: str, fingerprint: str) -> int:
    from .store_reads import read_one
    row = read_one(store,
        "SELECT checkpoint FROM search_vector_namespace_v2 WHERE user_id=? AND fingerprint=?",
        (uid, fingerprint))
    return int(row["checkpoint"]) if row else 0


def enqueue_refresh(store: Any, uid: str, rowid: int) -> None:
    """Stale live search results queue refresh for every known owner namespace."""
    with store._lock:
        store._connection.execute(
            "INSERT INTO search_vector_queue_v2(user_id,fingerprint,message_rowid,operation,created_at,revision)"
            " SELECT user_id,fingerprint,?,'upsert',?,1 FROM search_vector_namespace_v2 WHERE user_id=?"
            " ON CONFLICT(user_id,fingerprint,message_rowid) DO UPDATE SET "
            "operation='upsert',created_at=excluded.created_at,revision=revision+1",
            (rowid, time.time(), uid))


def check_namespace(store: Any, uid: str, settings: SemanticSettings) -> None:
    """Reject reusing the same collection name with different known settings."""
    from .store_reads import read_one
    current = config_fingerprint(settings)
    same_collection = read_one(store,
        "SELECT fingerprint FROM search_vector_namespace_v2 WHERE user_id=? AND collection=?",
        (uid, settings.qdrant_collection))
    if same_collection is not None and same_collection["fingerprint"] != current:
        raise SemanticUnavailable("use a separate collection for a different embedding configuration")
    if same_collection is not None:
        return
    count = read_one(store, "SELECT COUNT(*) FROM search_vector_namespace_v2 WHERE user_id=?", (uid,))[0]
    legacy = meta(store, f"fingerprint:{uid}", "")
    # Keep one slot available for an exact legacy namespace not yet imported.
    reserved_legacy = bool(legacy and legacy != current and read_one(store,
        "SELECT 1 FROM search_vector_namespace_v2 WHERE user_id=? AND fingerprint=?",
        (uid, legacy)) is None)
    if count >= MAX_FINGERPRINTS_PER_OWNER - int(reserved_legacy):
        raise SemanticUnavailable("owner index namespace limit reached")


def require_search_namespace(store: Any, uid: str, settings: SemanticSettings) -> None:
    """Read only from a registered exact scope or an exact legacy fingerprint."""
    current = config_fingerprint(settings)
    with store._lock:
        check_namespace(store, uid, settings)
        if store._connection.execute(
            "SELECT 1 FROM search_vector_namespace_v2 WHERE user_id=? AND fingerprint=?",
            (uid, current)).fetchone() is not None:
            return
        if meta(store, f"fingerprint:{uid}", "") == current:
            return
        raise SemanticUnavailable("verify the exact index namespace before semantic search")


def ensure_namespace(store: Any, uid: str, settings: SemanticSettings) -> str:
    """Internal index slices bind their frozen settings, not the active pointer."""
    fingerprint = config_fingerprint(settings)
    with store._lock:
        check_namespace(store, uid, settings)
        if store._connection.execute(
            "SELECT 1 FROM search_vector_namespace_v2 WHERE user_id=? AND fingerprint=?",
            (uid, fingerprint)).fetchone() is None:
            ensure_fingerprint(store, uid, settings)
    return fingerprint


def ensure_fingerprint(store: Any, uid: str, settings: SemanticSettings, *,
                       fresh_collection_verified: bool = False) -> dict[str, Any]:
    """Register one bounded namespace and migrate matching legacy metadata once.

    The legacy tables and checkpoint are not modified. No vector or source data
    is copied. The namespace insertion, exact legacy metadata import, and active
    pointer are one SQLite transaction, so interruption cannot mark a partial
    import as complete.
    """
    current = config_fingerprint(settings)
    with store._lock:
        db = store._connection
        check_namespace(store, uid, settings)
        previous = db.execute("SELECT fingerprint FROM search_vector_active_v2 WHERE user_id=?", (uid,)).fetchone()
        exists = db.execute(
            "SELECT 1 FROM search_vector_namespace_v2 WHERE user_id=? AND fingerprint=?",
            (uid, current)).fetchone()
        if exists and previous is not None and previous["fingerprint"] == current:
            return {"changed": False}
        db.execute("SAVEPOINT userio_vector_namespace")
        try:
            imported = 0
            if not exists:
                legacy = meta(store, f"fingerprint:{uid}", "")
                legacy_matches = legacy == current
                # The old fingerprint contains its collection but cannot be
                # reversed. Until the exact old namespace is registered, a
                # nonempty unknown collection cannot be proven distinct.
                if legacy and not legacy_matches and not fresh_collection_verified:
                    known_legacy = db.execute(
                        "SELECT 1 FROM search_vector_namespace_v2 WHERE user_id=? AND fingerprint=?",
                        (uid, legacy)).fetchone()
                    if known_legacy is None:
                        raise SemanticUnavailable("verify an empty new collection or restore the exact legacy settings first")
                try:
                    checkpoint = int(meta(store, f"checkpoint:{uid}", "0") or 0) if legacy_matches else 0
                    if checkpoint < 0:
                        raise ValueError("negative cursor")
                except ValueError as error:
                    raise SemanticUnavailable("legacy index checkpoint is invalid; preserve it for review") from error
                db.execute(
                    "INSERT INTO search_vector_namespace_v2(user_id,fingerprint,collection,checkpoint) VALUES(?,?,?,?)",
                    (uid, current, settings.qdrant_collection, checkpoint))
                if legacy_matches:
                    imported = db.execute(
                        "INSERT INTO search_vector_state_v2(user_id,fingerprint,message_rowid,conversation_id,message_id,"
                        "body_sha256,chunks,state,error,updated_at)"
                        " SELECT user_id,?,message_rowid,conversation_id,message_id,body_sha256,chunks,state,error,updated_at"
                        " FROM search_vector_state WHERE user_id=?", (current, uid)).rowcount
                    # Hard deletes have no live row. Import only if legacy
                    # state attributes that exact deleted row to this owner.
                    db.execute(
                        "INSERT INTO search_vector_queue_v2(user_id,fingerprint,message_rowid,operation,created_at)"
                        " SELECT ?,?,q.message_rowid,q.operation,q.created_at FROM search_vector_queue q"
                        " LEFT JOIN messages m ON m.rowid=q.message_rowid"
                        " LEFT JOIN search_vector_state s ON s.message_rowid=q.message_rowid"
                        " WHERE m.user_id=? OR (m.rowid IS NULL AND s.user_id=?)",
                        (uid, current, uid, uid))
                    db.execute(
                        "INSERT OR IGNORE INTO search_vector_queue_v2(user_id,fingerprint,message_rowid,operation,created_at)"
                        " SELECT ?,?,s.message_rowid,'delete',0 FROM search_vector_state s"
                        " LEFT JOIN messages m ON m.rowid=s.message_rowid AND m.user_id=s.user_id"
                        " WHERE s.user_id=? AND (m.rowid IS NULL OR m.deleted_at IS NOT NULL)",
                        (uid, current, uid))
            db.execute(
                "INSERT INTO search_vector_active_v2(user_id,fingerprint) VALUES(?,?)"
                " ON CONFLICT(user_id) DO UPDATE SET fingerprint=excluded.fingerprint", (uid, current))
            db.execute("RELEASE userio_vector_namespace")
        except BaseException:
            db.execute("ROLLBACK TO userio_vector_namespace")
            db.execute("RELEASE userio_vector_namespace")
            raise
        return {"changed": True, "imported": max(0, imported)}


def probe(settings: SemanticSettings) -> dict[str, Any]:
    """Cheap liveness for the owner status surface. Never raises."""
    if not settings.enabled or not settings.configured():
        return {"available": False, "reason": "not_configured"}
    try:
        status, result = qdrant_request(settings, "GET",
                                        f"/collections/{settings.qdrant_collection}", timeout=10)
    except SemanticUnavailable as error:
        return {"available": False, "reason": error.reason}
    if status == 404:
        return {"available": False, "reason": "collection_missing"}
    if status != 200:
        return {"available": False, "reason": f"qdrant http {status}"}
    info = result.get("result")
    config = info.get("config") if isinstance(info, dict) else None
    params = config.get("params") if isinstance(config, dict) else None
    vectors = params.get("vectors") if isinstance(params, dict) else None
    size = vectors.get("size") if isinstance(vectors, dict) else None
    points = info.get("points_count") if isinstance(info, dict) else None
    if (result.get("status") != "ok" or type(size) is not int or size <= 0
            or (points is not None and (type(points) is not int or points < 0))):
        return {"available": False, "reason": "invalid qdrant collection response"}
    if size != settings.dimensions:
        return {"available": False, "reason": "dimension_mismatch"}
    try:
        embed(settings, ["проверка индекса"])
    except SemanticUnavailable as error:
        return {"available": False, "reason": error.reason}
    return {"available": True, "reason": "", "dimensions": settings.dimensions,
            "points": points or 0}
