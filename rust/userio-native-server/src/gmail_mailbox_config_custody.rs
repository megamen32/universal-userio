//! Metadata-only fixed Himalaya TOML custody. No pinned TOML parser in the
//! native graph; do not read contents, infer mailbox address, retrieve
//! credentials or launch the configured binary.
use super::{effective_owner, open_path_at, CustodyError, Identity};
use std::{
    ffi::CStr,
    fs::{self, File, Metadata},
    os::fd::AsRawFd,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use userio_core::gmail_role_aliases::GmailAlias;
const MAX_TOML_BYTES: u64 = 1024 * 1024;
const PARTS: [&CStr; 5] = [
    c"home",
    c"roomhacker",
    c".config",
    c"himalaya",
    c"config.toml",
];

pub(super) struct GmailMailboxConfigCustody {
    owner: (u32, u32),
    paths: Vec<PathBuf>,
    descriptors: Vec<File>,
    identities: Vec<Identity>,
    selected_alias: GmailAlias,
}
fn validate(m: &Metadata, index: usize, owner: (u32, u32)) -> Result<(), CustodyError> {
    let (uid, gid) = owner;
    if uid == 0 {
        return Err(CustodyError::UnsupportedOwner);
    }
    let mode = m.mode() & 0o7777;
    let valid = match index {
        0 | 1 => m.is_dir() && (m.uid() == 0 || m.uid() == uid) && mode & 0o022 == 0,
        2 => m.is_dir() && m.uid() == uid && m.gid() == gid && mode & 0o022 == 0,
        3 | 4 => m.is_dir() && m.uid() == uid && m.gid() == gid && mode == 0o700,
        5 => {
            m.is_file()
                && m.uid() == uid
                && m.gid() == gid
                && mode == 0o600
                && m.nlink() == 1
                && (1..=MAX_TOML_BYTES).contains(&m.size())
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(CustodyError::InvalidMetadata)
    }
}
impl GmailMailboxConfigCustody {
    pub(super) fn select_fixed(alias: GmailAlias) -> Result<Self, CustodyError> {
        let root =
            open_path_at(libc::AT_FDCWD, c"/", true).map_err(|_| CustodyError::Unavailable)?;
        observe_fixed(root, Path::new("/"), alias)
    }
    pub(super) fn recheck(&self) -> Result<(), CustodyError> {
        if effective_owner() != self.owner {
            return Err(CustodyError::Changed);
        }
        for (index, ((path, fd), identity)) in self
            .paths
            .iter()
            .zip(&self.descriptors)
            .zip(&self.identities)
            .enumerate()
        {
            let pm = fs::symlink_metadata(path).map_err(|_| CustodyError::Unavailable)?;
            let fm = fd.metadata().map_err(|_| CustodyError::Unavailable)?;
            validate(&pm, index, self.owner)?;
            validate(&fm, index, self.owner)?;
            if Identity::from(&pm) != *identity || Identity::from(&fm) != *identity {
                return Err(CustodyError::Changed);
            }
        }
        Ok(())
    }
}
fn observe_fixed(
    root: File,
    path: &Path,
    alias: GmailAlias,
) -> Result<GmailMailboxConfigCustody, CustodyError> {
    let owner = effective_owner();
    let mut result = GmailMailboxConfigCustody {
        owner,
        paths: vec![path.to_owned()],
        descriptors: vec![root],
        identities: vec![],
        selected_alias: alias,
    };
    for (index, part) in PARTS.iter().enumerate() {
        let fd = open_path_at(
            result.descriptors.last().unwrap().as_raw_fd(),
            part,
            index != 4,
        )
        .map_err(|_| CustodyError::Unavailable)?;
        result
            .paths
            .push(result.paths.last().unwrap().join(part.to_str().unwrap()));
        result.descriptors.push(fd);
    }
    for (index, fd) in result.descriptors.iter().enumerate() {
        let meta = fd.metadata().map_err(|_| CustodyError::Unavailable)?;
        validate(&meta, index, owner)?;
        result.identities.push(Identity::from(&meta));
    }
    result.recheck()?;
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        ffi::CString,
        os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    };
    use userio_core::gmail_role_aliases::parse_alias_file;
    #[test]
    fn fixed_fictional_config_metadata_and_replacement_refusal() {
        if effective_owner().0 == 0 {
            return;
        }
        let root = std::env::temp_dir().join(format!(
            "userio-gmail-toml-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let dir = root.join("home/roomhacker/.config/himalaya");
        fs::create_dir_all(&dir).unwrap();
        // Fictional protected chain must not depend on the host's umask.
        for path in [
            root.clone(),
            root.join("home"),
            root.join("home/roomhacker"),
            root.join("home/roomhacker/.config"),
            dir.clone(),
        ] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let file = dir.join("config.toml");
        fs::write(
            &file,
            b"[accounts.fixture]\nemail='fictional@example.invalid'\n",
        )
        .unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let name = CString::new(root.as_os_str().as_bytes()).unwrap();
        let alias = parse_alias_file(b"fixture").ok().unwrap().ordered()[0].clone();
        let fd = open_path_at(libc::AT_FDCWD, &name, true).unwrap();
        let held = observe_fixed(fd, &root, alias).unwrap();
        assert!(held.recheck().is_ok());
        fs::rename(&file, file.with_extension("old")).unwrap();
        fs::write(&file, b"fictional replaced").unwrap();
        assert!(held.recheck().is_err());
        fs::remove_dir_all(&root).unwrap();
    }
}

#[cfg(feature = "gmail-mailbox-config")]
#[path = "gmail_mailbox_identity.rs"]
mod mailbox_identity;
#[cfg(feature = "gmail-mailbox-config")]
pub(super) use mailbox_identity::MailboxIdentity;
