# Pinned Himalaya 2.0.0 configured read boundary

The official [v2.0.0 tag](https://github.com/pimalaya/himalaya/tree/b1f6dece32c3afc97d44adeb148bf87e89fde140) resolves to commit `b1f6dece32c3afc97d44adeb148bf87e89fde140`. Its Cargo.lock pins pimalaya-cli 0.1.3 and pimalaya-config 0.1.1.

- [CLI arguments, pimalaya-cli 0.1.3](https://github.com/pimalaya/cli/blob/d4ee2d3882b14f77b94e1cf8d7789608fa98d4c5/src/clap/args.rs): global `-a/--account` and `-c/--config`; the latter takes paths, with colon delimiting multiple paths.
- [CLI path parser](https://github.com/pimalaya/cli/blob/d4ee2d3882b14f77b94e1cf8d7789608fa98d4c5/src/clap/parsers.rs): shell expansion then canonicalization (or expanded-path fallback).
- [TOML loader/account selection, pimalaya-config 0.1.1](https://github.com/pimalaya/config/blob/ea76dc45f839881ba3fb92726b107c9db4eecb26/src/toml.rs): explicit nonempty paths are checked and reopened via path-based `fs::read_to_string`; absent paths use platform defaults; the exact lowercase selector `default`, empty selector, or absent selector uses the marked default account. Other nonempty names use exact named lookup.
- [Himalaya's account resolution](https://github.com/pimalaya/himalaya/blob/b1f6dece32c3afc97d44adeb148bf87e89fde140/src/cli.rs) calls the above config loader and account selector.

Therefore, the configured Rust read/role named-account boundary refuses the exact lowercase reserved selector `default`; it cannot prove the marked default account equals the intended literal alias. Other ordinary lexical names, including `Default`, keep their existing behavior. The account-list parser remains lexical and keeps order.

The current protected same-open TOML observation is not proof that the child consumes that descriptor. The pinned CLI has a path-based reopen contract, not an established stdin or inherited-FD config contract. Do not bind the child by passing an unproved pathname or by changing HOME/config search; the native child-config binding remains unavailable. No provider, configuration data, executable installation, or child launch was used for this source audit.
