//! Fictional legacy topology parser. Not connected to a configuration descriptor or launcher.
use serde::{
    de::{IgnoredAny, MapAccess, Visitor},
    Deserialize, Deserializer,
};
use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Core,
    Gmail,
    Max,
    Sms,
    CallEvents,
    CallArchive,
    MatrixBridge,
    Secretary,
    Telegram,
    WhatsApp,
    SipSettings,
    Telemost,
}
const ROLES: &[(&str, &[&str], Role)] = &[
    (
        "core",
        &["python", "-m", "universal_userio.runtime"],
        Role::Core,
    ),
    (
        "gmail",
        &["python", "-m", "universal_userio.gmail_ingress"],
        Role::Gmail,
    ),
    (
        "max",
        &[
            "python",
            "-m",
            "universal_userio.max_ingress",
            "--backfill",
            "100",
        ],
        Role::Max,
    ),
    (
        "sms",
        &["python", "-m", "universal_userio.sms_ingress"],
        Role::Sms,
    ),
    (
        "call-events",
        &["python", "-m", "universal_userio.agentcall_ingress"],
        Role::CallEvents,
    ),
    (
        "call-archive",
        &["python", "-m", "universal_userio.agentcall_archive_ingress"],
        Role::CallArchive,
    ),
    (
        "matrix-bridge",
        &[
            "python",
            "/opt/userio-matrix-bridge/bridge.py",
            "--config",
            "/var/lib/userio-matrix-bridge/config.json",
        ],
        Role::MatrixBridge,
    ),
    (
        "secretary",
        &[
            "python",
            "/opt/userio-migration-deps/userio_hermes_dispatcher.py",
        ],
        Role::Secretary,
    ),
    (
        "telegram",
        &["/usr/local/bin/userio-telegram-grammers"],
        Role::Telegram,
    ),
    (
        "whatsapp",
        &["node", "/opt/userio-whatsapp-qr/server.mjs"],
        Role::WhatsApp,
    ),
    (
        "sip-settings",
        &["python", "-m", "universal_userio.sip_connections"],
        Role::SipSettings,
    ),
    (
        "telemost",
        &["python", "-m", "universal_userio.telemost.worker"],
        Role::Telemost,
    ),
];

fn default_primary() -> String {
    "core".to_owned()
}

fn ignore_environment<'de, D: Deserializer<'de>>(d: D) -> Result<(), D::Error> {
    struct Env;
    impl<'de> Visitor<'de> for Env {
        type Value = ();
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("environment object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok(())
        }
    }
    d.deserialize_map(Env)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    #[serde(default = "default_primary")]
    primary: String,
    processes: Vec<Worker>,
    #[serde(default, rename = "ready_url")]
    _ready_url: Option<IgnoredAny>,
    #[serde(default, rename = "health_urls")]
    _health_urls: Option<IgnoredAny>,
    #[serde(default, rename = "health_sockets")]
    _health_sockets: Option<IgnoredAny>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Worker {
    name: String,
    command: Vec<String>,
    #[serde(
        default,
        deserialize_with = "ignore_environment",
        rename = "environment"
    )]
    _environment: (),
    #[serde(default, rename = "cwd")]
    _cwd: Option<IgnoredAny>,
    #[serde(default, rename = "uid")]
    _uid: Option<IgnoredAny>,
    #[serde(default, rename = "gid")]
    _gid: Option<IgnoredAny>,
    #[serde(default, rename = "groups")]
    _groups: Option<IgnoredAny>,
}
struct BackendTopology {
    roles: Vec<Role>,
}

/// The exact known generated backend role/argv subset, not generalized legacy command execution.
/// No environment value, command string, identity field or endpoint can leave this parser.
fn parse_legacy_backend_topology(input: &[u8]) -> Result<BackendTopology, ()> {
    if input.is_empty() || input.len() > 1024 * 1024 {
        return Err(());
    }
    let manifest: Manifest = serde_json::from_slice(input).map_err(|_| ())?;
    if manifest.primary != "core"
        || manifest.processes.is_empty()
        || manifest.processes.len() > ROLES.len()
    {
        return Err(());
    }
    let mut roles = Vec::new();
    for worker in manifest.processes {
        let (_, _, role) = ROLES
            .iter()
            .find(|(name, command, _)| {
                worker.name == *name
                    && worker
                        .command
                        .iter()
                        .map(String::as_str)
                        .eq(command.iter().copied())
            })
            .ok_or(())?;
        if roles.contains(role) {
            return Err(());
        }
        roles.push(*role);
    }
    if !roles.contains(&Role::Core) {
        return Err(());
    }
    Ok(BackendTopology { roles })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_roles_only_environment_ignored() {
        let bytes = br#"{"processes":[{"name":"core","command":["python","-m","universal_userio.runtime"],"environment":{"FICTIONAL":"opaque"}},{"name":"telegram","command":["/usr/local/bin/userio-telegram-grammers"],"uid":123}]}"#;
        let got = parse_legacy_backend_topology(bytes).unwrap();
        assert!(got.roles == [Role::Core, Role::Telegram]);
    }
    #[test]
    fn malformed_unknown_or_duplicate_not_accepted() {
        for bytes in [
            br#"{"processes":[]}"#.as_slice(),
            br#"{"processes":[{"name":"core","command":["python","-m","universal_userio.runtime"],"environment":[]}]}"#,
            br#"{"processes":[{"name":"core","command":["unapproved"]}]}"#,
            br#"{"processes":[{"name":"core","command":["python","-m","universal_userio.runtime"]},{"name":"core","command":["python","-m","universal_userio.runtime"]}]}"#,
            br#"{"primary":"other","processes":[{"name":"core","command":["python","-m","universal_userio.runtime"]}]}"#,
            br#"{"processes":[{"name":"core","command":["python","-m","universal_userio.runtime"],"environment":{},"environment":{}}]}"#,
        ] { assert!(parse_legacy_backend_topology(bytes).is_err()); }
    }
}
