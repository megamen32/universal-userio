# Connector contract v1

This is an internal, language-neutral JSON/HTTP contract; it does not change the public UserIO API or MCP. A connector is trusted application configuration, never a URL supplied by an MCP client. Register exactly one connector per `(user_id, account_ref)`; duplicates fail closed. Accounts remain owned and authorized by UserIO. Discovery is not authorization.

## Discovery

Both endpoints require `Authorization: Bearer <token>` from trusted configuration. The token must never appear in JSON, the endpoint URL, logs or MCP input. Redirects are rejected. `GET /v1/capabilities` returns JSON:

```json
{"version":1,"capabilities":["channels.read"]}
```

## Execute

`POST /v1/execute` takes JSON. A read has exactly one target, either `chat_id` or `message_id`; IDs are scoped to the locally authorized account. No credentials or private stored message bodies are included in the request.

```json
{"version":1,"request_id":"a-unique-request","operation":"channels.read","account_ref":"account","input":{"chat_id":"conversation"}}
```

The connector echoes `request_id`. Results use the existing UserIO read shapes:

```json
{"version":1,"request_id":"a-unique-request","ok":true,"result":{"chat":{"id":"conversation","messages":[]}}}
```

For `message_id`, the result contains `message` instead of `chat`. Errors have this shape:

```json
{"version":1,"request_id":"a-unique-request","ok":false,"error":{"code":"not_found"}}
```

Error codes: `unsupported_operation`, `invalid_request`, `forbidden`, `not_found`, `unavailable`, `unknown`. A timeout or invalid execute response is `unknown`: do not automatically retry with another connector. A discovery failure is `unavailable`. The implementation limits responses and sets network timeouts.

## Registration

The trusted server environment variable `USERIO_CONNECTORS_V1` is a JSON array, for example:

```json
[{"user_id":"owner","account_ref":"account","url":"http://127.0.0.1:8080","token_file":"/run/secrets/connector-token"}]
```

This is operator-controlled service configuration, not user input. The token file is administrator-owned and read on each request. Register only trusted endpoints, and use TLS where the network is not trusted. Unregistered accounts retain their existing local read path without network traffic. Registered reads require an existing locally owned conversation, enabled account read permission, UserIO read capability and applicable token/chat grant before discovery or dispatch. A configured connector must advertise the operation; duplicate registrations, unauthorized targets and unsupported operations fail closed. For an in-process test or application registration, construct `HttpConnector(url, token=token)` or `HttpConnector(url, token_file=path)` and register it with `ConnectorRegistry({(user_id, account_ref): [connector]})`.

V1 currently supports one exact target, not cursor pagination. `before_id` on a configured connector is rejected; `history_limit` is applied by the core to the returned messages. No other connector operation is defined by this document.
