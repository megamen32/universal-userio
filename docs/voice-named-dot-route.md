# Alternate incoming phone-to-Dot routing

The existing primary caller path (owner mode, current Dot switch and assistant
fallback) is unchanged. The optional alternate route is available only through
the already-established, dedicated host incoming socket. It is not a new
caller-authentication mechanism or an owner-mode grant. Unconfigured callers
retain existing handling; the existing host dialplan still decides whether
a call is admitted/answered at all.

## Private configuration and operator gate

`AGENTCALL_PHONE_DOT_MAP` is an optional path to the owner-managed private
mapping file. Each nonblank line contains two fields:

```text
<CANONICAL_CALLER_DIGITS> <EXACT_REGISTERED_DOT_NAME>
```

Numbers are canonical normalized ASCII digits, without a prefix or punctuation.
Use an exact registered name from the existing `AGENTCALL_DOTS` configuration;
never use the first-Dot alias. Duplicate caller entries, duplicate registered
names, the currently selected primary Dot, reused bridge endpoints, unreadable/invalid active configuration and
unavailable matched names are refused. No real numbers, endpoint values or
account addresses belong in the repository.

Before enabling this mapping, the authorized operator must verify that the
existing host PBX caller admission permits exactly the intended caller and that
the separately configured Dot bridge actually terminates at the intended
registered private Dot/account. This change does not add a caller to a PBX
allowlist, modify socket/host permissions, or prove that a supplied caller ID
is authenticated. Do not use the mapping to widen owner permissions. Without
host admission and a confirmed bridge, no alternate-call acceptance is claimed.

The alternate route stays in the existing guest mode if the Dot does not
answer or leaves. It never uses the owner's context, QA promotion, physical
phone key listener, or owner redial shortcut. Existing primary caller behavior
and 0/* assistant fallback remain unchanged. The existing audio transport
continues to close its local writer; remote closure is not acknowledged, so
switching directly between two Dot sessions with key 1 is deliberately not
implemented by this change.

The authorized owner cabinet has a simple form under **«Маршруты звонков
Dot»** that reads and saves this same private mapping file. It validates every
row against the registered `AGENTCALL_DOTS` names, the primary Dot and the
shared endpoint rules before replacing the file atomically; invalid input or a
failed save leaves the existing file byte-for-byte unchanged. The UserIO HTTP
service must see the same `AGENTCALL_DOTS`, `AGENTCALL_DOT_SWITCH` and
`AGENTCALL_PHONE_DOT_MAP` settings as the gateway to show and save the map.
Non-owners are refused, and the form only changes this private map: it does not
alter PBX admission, caller permissions or any public route.

Unset the private mapping through the ordinary configuration management path
to disable alternate routing. No additional remote calling endpoint is
introduced.
