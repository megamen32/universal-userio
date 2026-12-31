//! Fixed legacy topology parser. Only private retained descriptor custody can invoke the source path.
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

// The generated backend environment is string-valued. Keep it opaque, refuse
// duplicate names and invalid process-environment strings without echoing them.
#[derive(Default)]
struct RetainedEnvironment(std::collections::BTreeMap<String, String>);

fn retain_environment<'de, D: Deserializer<'de>>(d: D) -> Result<RetainedEnvironment, D::Error> {
    struct Env;
    impl<'de> Visitor<'de> for Env {
        type Value = RetainedEnvironment;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("environment object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut environment = std::collections::BTreeMap::new();
            while let Some((key, value)) = map.next_entry::<String, String>()? {
                if key.is_empty()
                    || key.contains(['=', '\0'])
                    || value.contains('\0')
                    || environment.insert(key, value).is_some()
                {
                    return Err(serde::de::Error::custom("invalid environment"));
                }
            }
            Ok(RetainedEnvironment(environment))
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
        deserialize_with = "retain_environment",
        rename = "environment"
    )]
    _environment: RetainedEnvironment,
    #[serde(default, rename = "cwd")]
    _cwd: Option<IgnoredAny>,
    #[serde(default, rename = "uid")]
    _uid: Option<IgnoredAny>,
    #[serde(default, rename = "gid")]
    _gid: Option<IgnoredAny>,
    #[serde(default, rename = "groups")]
    _groups: Option<IgnoredAny>,
}
pub(super) struct BackendTopology {
    roles: Vec<Role>,
    environments: Vec<RetainedEnvironment>,
}

/// The exact known generated backend role/argv subset, not generalized legacy command execution.
/// No environment value, command string, identity field or endpoint can leave this parser.
pub(super) fn parse_legacy_backend_topology(input: &[u8]) -> Result<BackendTopology, ()> {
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
    let mut environments = Vec::new();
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
        environments.push(worker._environment);
    }
    if !roles.contains(&Role::Core) {
        return Err(());
    }
    Ok(BackendTopology {
        roles,
        environments,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_roles_and_private_environment_retained() {
        let bytes = br#"{"processes":[{"name":"core","command":["python","-m","universal_userio.runtime"],"environment":{"FICTIONAL":"opaque"}},{"name":"telegram","command":["/usr/local/bin/userio-telegram-grammers"],"uid":123}]}"#;
        let got = parse_legacy_backend_topology(bytes).unwrap();
        assert!(got.roles == [Role::Core, Role::Telegram]);
        assert_eq!(got.environments[0].0.len(), 1);
        assert!(got.environments[1].0.is_empty());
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
