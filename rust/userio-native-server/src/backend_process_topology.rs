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
    cwd: Option<String>,
    #[serde(default, rename = "uid")]
    uid: Option<u32>,
    #[serde(default, rename = "gid")]
    gid: Option<u32>,
    #[serde(default, rename = "groups")]
    groups: Option<Vec<u32>>,
}
pub(super) struct BackendTopology {
    roles: Vec<Role>,
    workers: Vec<Worker>,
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
    let mut workers = Vec::new();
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
        workers.push(worker);
    }
    if !roles.contains(&Role::Core) {
        return Err(());
    }
    Ok(BackendTopology {
        roles,
        environments,
    })
}

#[cfg(target_os = "linux")]
impl BackendTopology {
    /// This is a private translation into the existing owned-worker spec only.
    /// No command is constructed or spawned, and no caller sees raw environment.
    /// Nonroot execution must already match explicitly generated UID/GID/groups.
    pub(super) fn take_matching_telegram_spec(
        self,
        owner: (u32, u32),
        groups: &[u32],
    ) -> Result<Option<crate::startup_effects::TelegramProcessSpec>, ()> {
        let Some(worker) = self
            .workers
            .into_iter()
            .find(|worker| worker.name == "telegram")
        else {
            return Ok(None);
        };
        let (uid, gid) = owner;
        if uid == 0
            || worker.uid != Some(uid)
            || worker.gid != Some(gid)
            || worker.cwd.as_deref() != Some("/opt/universal-userio")
        {
            return Err(());
        }
        let mut selected_groups = worker.groups.ok_or(())?;
        let mut actual_groups = groups.to_vec();
        selected_groups.sort_unstable();
        actual_groups.sort_unstable();
        if selected_groups != actual_groups {
            return Err(());
        }
        let exact_row = serde_json::json!({
            "name": "telegram",
            "command": ["/usr/local/bin/userio-telegram-grammers"],
            "cwd": "/opt/universal-userio",
            "uid": uid,
            "gid": gid,
            "groups": selected_groups,
            "environment": worker._environment.0,
        });
        crate::startup_effects::TelegramProcessSpec::from_existing_process(&exact_row)
            .map(Some)
            .map_err(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_roles_and_private_environment_retained() {
        let bytes = br#"{"processes":[{"name":"core","command":["python","-m","universal_userio.runtime"],"environment":{"FICTIONAL":"opaque"}},{"name":"telegram","command":["/usr/local/bin/userio-telegram-grammers"],"uid":123}]}"#;
        let got = parse_legacy_backend_topology(bytes).unwrap();
        assert!(got.roles == [Role::Core, Role::Telegram]);
        assert_eq!(got.workers[0]._environment.0.len(), 1);
        assert!(got.workers[1]._environment.0.is_empty());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn exact_existing_telegram_spec_identity_only() {
        let bytes = br#"{"processes":[{"name":"core","command":["python","-m","universal_userio.runtime"]},{"name":"telegram","command":["/usr/local/bin/userio-telegram-grammers"],"cwd":"/opt/universal-userio","uid":123,"gid":456,"groups":[9,10],"environment":{"FIXTURE":"fictional"}}]}"#;
        assert!(parse_legacy_backend_topology(bytes)
            .unwrap()
            .take_matching_telegram_spec((123, 456), &[10, 9])
            .unwrap()
            .is_some());
        assert!(parse_legacy_backend_topology(bytes)
            .unwrap()
            .take_matching_telegram_spec((124, 456), &[10, 9])
            .is_err());
        assert!(parse_legacy_backend_topology(bytes)
            .unwrap()
            .take_matching_telegram_spec((123, 456), &[9])
            .is_err());
        assert!(parse_legacy_backend_topology(bytes)
            .unwrap()
            .take_matching_telegram_spec((0, 456), &[10, 9])
            .is_err());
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
