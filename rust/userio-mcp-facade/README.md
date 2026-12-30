# userio-mcp-facade

One reusable MCP server (stdio, JSON-RPC 2.0) over the
[connector contract v1](../../docs/connector-contract-v1.md). It is given one or
several trusted connector addresses, asks each `GET /v1/capabilities`, and
offers only the MCP tools that some exact account can carry. Adding a provider
is a configuration entry; the program has no provider names.

```sh
userio-mcp-facade --config facade.json   # or USERIO_MCP_FACADE_CONFIG
```

```json
{"timeout_ms":10000,"connectors":[
  {"account_ref":"acct-1","url":"http://127.0.0.1:8080","token_file":"/run/secrets/c1",
   "allow":["channels.read","history","reply","reconcile"]}]}
```

| Tool | Contract operation | Notes |
| --- | --- | --- |
| `accounts` | discovery | accounts, `ready`/`unavailable`, operations usable now |
| `read_chat` | `channels.read` | exactly one of `chat_id`, `message_id` |
| `read_history` | `history` | `limit` 1–100 (50), opaque `cursor` |
| `send_text` | `reply` (draft envelope) | client's stable `request_id`; readback via `reconcile` |
| `message_buttons` | `message.buttons` | One tool to send, read send status, or poll taps with a cursor. |
| `send_status` | `reconcile` | read-only readback of an earlier send |

Rules (from the contract, not new ones):

- A capability is not a permission: an operation is usable only when the
  operator's `allow` for that exact account grants it **and** exactly one
  connector of that account advertises it. Otherwise the call is refused with
  `forbidden`, `unsupported_operation`, `ambiguous_route` or `unavailable`,
  `effect:"none"`, before anything is sent. No other account or connector is tried.
- Failed or unclear discovery of any connector of an account makes the account
  `unavailable` (fail closed).
- One attempt per call. A send whose answer is lost, malformed or for another
  `request_id` is read back with `reconcile` (input `{request_id, peer_ref}`);
  `sent` is reported with `confirmed_by:"readback"`, `absent` as `not_sent`,
  anything else as `unknown`/`effect:"unknown"`. The text is never sent again
  (`resent:false`). Without a `reconcile` carrier the result stays `unknown`.
- The facade holds no provider session and no delivery journal; connectors own
  their sessions and idempotency per `request_id`.

Tests (`cargo test`) drive the real binary over MCP stdio against invented
HTTP connectors: one provider, several with different abilities, permission
narrower than capability, conflicting routes, wrong account, unreachable
connector, and a lost answer that is read back and not resent.
