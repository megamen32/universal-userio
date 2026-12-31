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
    Ok(BackendTopology { roles, workers })
}

// Other legacy roles have no existing native process adapter. Preserve only a
// fixed role and exact generated environment; never manufacture a launcher.
#[cfg(target_os = "linux")]
enum PrivateRoleSpec {
    Telegram(crate::startup_effects::TelegramProcessSpec),
    Unported {
        role: Role,
        fixed_argv: &'static [&'static str],
        cwd: &'static str,
        owner: (u32, u32),
        groups: Vec<u32>,
        environment: RetainedEnvironment,
    },
}

#[cfg(target_os = "linux")]
pub(super) struct BackendRoleSpecs {
    specs: Vec<PrivateRoleSpec>,
}

#[cfg(target_os = "linux")]
impl BackendRoleSpecs {
    pub(super) fn select_dormant_gmail_role(
        &self,
    ) -> Result<Option<super::gmail_role_selection::SelectedGmailRole>, ()> {
        let Some(environment) = self.specs.iter().find_map(|spec| match spec {
            PrivateRoleSpec::Unported {
                role: Role::Gmail,
                environment,
                ..
            } => Some(&environment.0),
            _ => None,
        }) else {
            return Ok(None);
        };
        super::gmail_role_selection::SelectedGmailRole::from_protected_role(environment).map(Some)
    }
    #[cfg(feature = "sms-native-history-provider")]
    pub(super) fn select_dormant_sms_role(
        &self,
    ) -> Result<Option<super::sms_native_provider_selection::SelectedSmsRole>, ()> {
        let Some(environment) = self.specs.iter().find_map(|spec| match spec {
            PrivateRoleSpec::Unported {
                role: Role::Sms,
                environment,
                ..
            } => Some(&environment.0),
            _ => None,
        }) else {
            return Ok(None);
        };
        let core = self
            .specs
            .iter()
            .find_map(|spec| match spec {
                PrivateRoleSpec::Unported {
                    role: Role::Core,
                    environment,
                    ..
                } => Some(&environment.0),
                _ => None,
            })
            .ok_or(())?;
        super::sms_native_provider_selection::SelectedSmsRole::from_protected_roles(
            core,
            environment,
        )
        .map(Some)
    }

    /// Names only, exact original generated order. No environment, command or
    /// launcher object can leave this private role model.
    pub(super) fn slot_names(&self) -> Result<Vec<String>, ()> {
        self.specs
            .iter()
            .map(|spec| match spec {
                PrivateRoleSpec::Telegram(_) => Ok("telegram".to_owned()),
                PrivateRoleSpec::Unported { role, .. } => ROLES
                    .iter()
                    .find(|(_, _, selected)| selected == role)
                    .map(|(name, _, _)| (*name).to_owned())
                    .ok_or(()),
            })
            .collect()
    }
}

#[cfg(target_os = "linux")]
fn matching_groups(worker: &Worker, owner: (u32, u32), groups: &[u32]) -> Result<Vec<u32>, ()> {
    let (uid, gid) = owner;
    if uid == 0
        || worker.uid != Some(uid)
        || worker.gid != Some(gid)
        || worker.cwd.as_deref() != Some("/opt/universal-userio")
    {
        return Err(());
    }
    let mut selected_groups = worker.groups.clone().ok_or(())?;
    let mut actual_groups = groups.to_vec();
    selected_groups.sort_unstable();
    actual_groups.sort_unstable();
    if selected_groups != actual_groups {
        return Err(());
    }
    Ok(selected_groups)
}

#[cfg(target_os = "linux")]
fn exact_telegram_spec(
    worker: Worker,
    owner: (u32, u32),
    groups: Vec<u32>,
) -> Result<crate::startup_effects::TelegramProcessSpec, ()> {
    let (uid, gid) = owner;
    let exact_row = serde_json::json!({
        "name": "telegram",
        "command": ["/usr/local/bin/userio-telegram-grammers"],
        "cwd": "/opt/universal-userio",
        "uid": uid,
        "gid": gid,
        "groups": groups,
        "environment": worker._environment.0,
    });
    crate::startup_effects::TelegramProcessSpec::from_existing_process(&exact_row).map_err(|_| ())
}

#[cfg(target_os = "linux")]
impl BackendTopology {
    /// This is a private translation into the existing owned-worker spec only.
    /// No command is constructed or spawned, and no caller sees raw environment.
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
        let matching = matching_groups(&worker, owner, groups)?;
        exact_telegram_spec(worker, owner, matching).map(Some)
    }

    /// Entire generated role set is accepted only if every row matches the
    /// already-running nonroot identity and exact supported deployment cwd.
    /// Unported roles retain fixed specifications, not runnable native owners.
    pub(super) fn take_matching_role_specs(
        self,
        owner: (u32, u32),
        groups: &[u32],
    ) -> Result<BackendRoleSpecs, ()> {
        let mut specs = Vec::new();
        for (role, worker) in self.roles.into_iter().zip(self.workers) {
            let matching = matching_groups(&worker, owner, groups)?;
            let (_, argv, _) = ROLES
                .iter()
                .find(|(_, _, selected)| *selected == role)
                .ok_or(())?;
            let spec = if role == Role::Telegram {
                PrivateRoleSpec::Telegram(exact_telegram_spec(worker, owner, matching)?)
            } else {
                PrivateRoleSpec::Unported {
                    role,
                    fixed_argv: argv,
                    cwd: "/opt/universal-userio",
                    owner,
                    groups: matching,
                    environment: worker._environment,
                }
            };
            specs.push(spec);
        }
        Ok(BackendRoleSpecs { specs })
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
    #[cfg(target_os = "linux")]
    #[test]
    fn exact_all_generated_roles_remain_inert_and_mismatch_refuses_whole_set() {
        let rows: Vec<_> = ROLES
            .iter()
            .map(|(name, argv, _)| {
                serde_json::json!({
                    "name": name, "command": argv, "cwd": "/opt/universal-userio",
                    "uid": 123, "gid": 456, "groups": [9,10], "environment": {}
                })
            })
            .collect();
        let data = serde_json::to_vec(&serde_json::json!({"processes":rows})).unwrap();
        let proven = parse_legacy_backend_topology(&data)
            .unwrap()
            .take_matching_role_specs((123, 456), &[10, 9])
            .unwrap();
        assert_eq!(proven.specs.len(), ROLES.len());
        assert_eq!(
            proven
                .specs
                .iter()
                .filter(|spec| matches!(spec, PrivateRoleSpec::Telegram(_)))
                .count(),
            1
        );
        assert!(parse_legacy_backend_topology(&data)
            .unwrap()
            .take_matching_role_specs((124, 456), &[10, 9])
            .is_err());
        assert!(parse_legacy_backend_topology(&data)
            .unwrap()
            .take_matching_role_specs((123, 456), &[9])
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
