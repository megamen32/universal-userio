# Pinned Himalaya 2.0.0 configured read boundary

The official [v2.0.0 tag](https://github.com/pimalaya/himalaya/tree/b1f6dece32c3afc97d44adeb148bf87e89fde140) resolves to commit `b1f6dece32c3afc97d44adeb148bf87e89fde140`. Its Cargo.lock pins pimalaya-cli 0.1.3 and pimalaya-config 0.1.1.

- [CLI arguments, pimalaya-cli 0.1.3](https://github.com/pimalaya/cli/blob/d4ee2d3882b14f77b94e1cf8d7789608fa98d4c5/src/clap/args.rs): global `-a/--account` and `-c/--config`; the latter takes paths, with colon delimiting multiple paths.
- [CLI path parser](https://github.com/pimalaya/cli/blob/d4ee2d3882b14f77b94e1cf8d7789608fa98d4c5/src/clap/parsers.rs): shell expansion then canonicalization (or expanded-path fallback).
- [TOML loader/account selection, pimalaya-config 0.1.1](https://github.com/pimalaya/config/blob/ea76dc45f839881ba3fb92726b107c9db4eecb26/src/toml.rs): explicit nonempty paths are checked and reopened via path-based `fs::read_to_string`; absent paths use platform defaults; the exact lowercase selector `default`, empty selector, or absent selector uses the marked default account. Other nonempty names use exact named lookup.
- [Himalaya's account resolution](https://github.com/pimalaya/himalaya/blob/b1f6dece32c3afc97d44adeb148bf87e89fde140/src/cli.rs) calls the above config loader and account selector.

Therefore, the configured Rust read/role named-account boundary refuses the exact lowercase reserved selector `default`; it cannot prove the marked default account equals the intended literal alias. Other ordinary lexical names, including `Default`, keep their existing behavior. The account-list parser remains lexical and keeps order.

The current protected same-open TOML observation is not proof that the child consumes that descriptor. The pinned CLI has a path-based reopen contract, not an established stdin or inherited-FD config contract. Do not bind the child by passing an unproved pathname or by changing HOME/config search; the native child-config binding remains unavailable. No provider, configuration data, executable installation, or child launch was used for this source audit.


## Fixed Inbox consistency

The pinned [raw IMAP search](https://github.com/pimalaya/himalaya/blob/b1f6dece32c3afc97d44adeb148bf87e89fde140/src/imap/envelope/search.rs) and [raw fetch](https://github.com/pimalaya/himalaya/blob/b1f6dece32c3afc97d44adeb148bf87e89fde140/src/imap/fetch.rs) take the literal mailbox flag. The [shared message read](https://github.com/pimalaya/himalaya/blob/b1f6dece32c3afc97d44adeb148bf87e89fde140/src/shared/message/read.rs) resolves it through the [shared mailbox argument](https://github.com/pimalaya/himalaya/blob/b1f6dece32c3afc97d44adeb148bf87e89fde140/src/shared/mailbox/arg.rs). Pinned [Account context](https://github.com/pimalaya/himalaya/blob/b1f6dece32c3afc97d44adeb148bf87e89fde140/src/account/context.rs) lowercases alias keys and extends the global map with the selected account map; account aliases override global ones. The fixed read role uses Inbox in all three commands.

Protected metadata therefore rejects an effective Inbox alias whose target is not the same IMAP INBOX (ASCII case-insensitive), including ambiguous conflicting case variants in the winning scope. An absent alias, a case-equivalent identity alias, or a selected-account identity override of a global alias is accepted. Other mailboxes and other accounts do not alter this decision. This is a negative source validation only; it does not resolve the missing same-open child binding.


## PLAIN identity consistency

The ordinary legacy Gmail enrollment writes `imap.sasl.plain.username` from the account email; the runtime compares the configured mailbox address with the registered display identity. Pinned [Himalaya SASL config](https://github.com/pimalaya/himalaya/blob/b1f6dece32c3afc97d44adeb148bf87e89fde140/src/config.rs) treats `username` as an alias of the shell-expanded `authcid` field, and preserves optional `authzid`. Its Cargo.lock pins pimalaya-stream 0.1.2; the official [pinned PLAIN credential structure](https://github.com/pimalaya/stream/blob/781e3b132f5c9ae5dfd031c45d47ac593d6fe9b8/src/sasl.rs) distinguishes authentication and optional authorization identity.

The protected metadata keeps the lexical address observation separate from the PLAIN identity check. A named mailbox is matchable only when one PLAIN username/authcid selector equals the exact expected canonical address, requires no shell expansion, and any authorization identity is absent, empty, or identical. Duplicate selectors, other/ambiguous mechanisms, expansion or mismatched identities remain unproved. No password, raw authentication identity, or provider result is exported. This is still not child config consumption or successful authentication.
