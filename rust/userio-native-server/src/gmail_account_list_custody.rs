//! Fixed legacy account-list file custody only. No TOML, mailbox address,
//! provider credential, process launch, account grant or sink.
use super::{effective_owner, open_path_at, CustodyError, Identity};
use std::{
    ffi::CStr,
    fs::{self, File, Metadata},
    io::Read,
    os::fd::{AsRawFd, FromRawFd},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use userio_core::gmail_role_aliases::{parse_alias_file, GmailAliases};
const MAX_ACCOUNT_LIST_BYTES: u64 = 64 * 1024;
const PARTS: [&CStr; 4] = [c"var", c"lib", c"universal-userio", c"gmail-accounts.txt"];

pub(super) struct GmailAccountListCustody {
    owner: (u32, u32),
    paths: Vec<PathBuf>,
    descriptors: Vec<File>,
    identities: Vec<Identity>,
    aliases: GmailAliases,
}
fn validate(m: &Metadata, index: usize, owner: (u32, u32)) -> Result<(), CustodyError> {
    let (uid, gid) = owner;
    if uid == 0 {
        return Err(CustodyError::UnsupportedOwner);
    }
    let mode = m.mode() & 0o7777;
    let valid = match index {
        0..=2 => m.is_dir() && (m.uid() == 0 || m.uid() == uid) && mode & 0o022 == 0,
        3 => m.is_dir() && m.uid() == uid && m.gid() == gid && mode == 0o700,
        4 => {
            m.is_file()
                && m.uid() == uid
                && m.gid() == gid
                && mode == 0o600
                && m.nlink() == 1
                && m.size() <= MAX_ACCOUNT_LIST_BYTES
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(CustodyError::InvalidMetadata)
    }
}
fn recheck(
    owner: (u32, u32),
    paths: &[PathBuf],
    descriptors: &[File],
    identities: &[Identity],
) -> Result<(), CustodyError> {
    if effective_owner() != owner {
        return Err(CustodyError::Changed);
    }
    for (index, ((path, fd), identity)) in paths.iter().zip(descriptors).zip(identities).enumerate()
    {
        let pathmeta = fs::symlink_metadata(path).map_err(|_| CustodyError::Unavailable)?;
        let fdmeta = fd.metadata().map_err(|_| CustodyError::Unavailable)?;
        validate(&pathmeta, index, owner)?;
        validate(&fdmeta, index, owner)?;
        if Identity::from(&pathmeta) != *identity || Identity::from(&fdmeta) != *identity {
            return Err(CustodyError::Changed);
        }
    }
    Ok(())
}
fn read_leaf(root: File, path: &Path) -> Result<GmailAccountListCustody, CustodyError> {
    let owner = effective_owner();
    let mut paths = vec![path.to_owned()];
    let mut descriptors = vec![root];
    for (index, part) in PARTS.iter().enumerate() {
        let next = open_path_at(descriptors.last().unwrap().as_raw_fd(), part, index != 3)
            .map_err(|_| CustodyError::Unavailable)?;
        paths.push(paths.last().unwrap().join(part.to_str().unwrap()));
        descriptors.push(next);
    }
    let identities = descriptors
        .iter()
        .enumerate()
        .map(|(index, fd)| {
            let meta = fd.metadata().map_err(|_| CustodyError::Unavailable)?;
            validate(&meta, index, owner)?;
            Ok(Identity::from(&meta))
        })
        .collect::<Result<Vec<_>, CustodyError>>()?;
    recheck(owner, &paths, &descriptors, &identities)?;
    let flags =
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOCTTY;
    // SAFETY: retained exact parent directory, fixed NUL-terminated leaf; no create.
    let fd = unsafe { libc::openat(descriptors[3].as_raw_fd(), PARTS[3].as_ptr(), flags) };
    if fd < 0 {
        return Err(CustodyError::Unavailable);
    }
    // SAFETY: checked newly-owned descriptor.
    let mut file = unsafe { File::from_raw_fd(fd) };
    let check_read = |file: &File| -> Result<(), CustodyError> {
        let meta = file.metadata().map_err(|_| CustodyError::Unavailable)?;
        validate(&meta, 4, owner)?;
        if Identity::from(&meta) != identities[4] {
            return Err(CustodyError::Changed);
        }
        Ok(())
    };
    check_read(&file)?;
    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_ACCOUNT_LIST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| CustodyError::Unavailable)?;
    check_read(&file)?;
    recheck(owner, &paths, &descriptors, &identities)?;
    if bytes.len() as u64 != identities[4].size {
        return Err(CustodyError::Changed);
    }
    let result = parse_alias_file(&bytes);
    bytes.fill(0);
    let aliases = result.map_err(|_| CustodyError::InvalidManifest)?;
    check_read(&file)?;
    recheck(owner, &paths, &descriptors, &identities)?;
    Ok(GmailAccountListCustody {
        owner,
        paths,
        descriptors,
        identities,
        aliases,
    })
}
impl GmailAccountListCustody {
    // Private ordered schedule source, after the exact fixed list recheck.
    pub(super) fn selected_order(
        &self,
    ) -> Result<&[userio_core::gmail_role_aliases::GmailAlias], CustodyError> {
        self.recheck()?;
        Ok(self.aliases.ordered())
    }
    pub(super) fn contains_selected_alias(
        &self,
        alias: &userio_core::gmail_role_aliases::GmailAlias,
    ) -> Result<bool, CustodyError> {
        self.recheck()?;
        Ok(
            userio_core::gmail_role_aliases::is_literal_named_himalaya_alias(alias.as_str())
                && self.aliases.ordered().iter().any(|selected| selected == alias),
        )
    }
    pub(super) fn select_fixed() -> Result<Self, CustodyError> {
        let root =
            open_path_at(libc::AT_FDCWD, c"/", true).map_err(|_| CustodyError::Unavailable)?;
        read_leaf(root, Path::new("/"))
    }
    pub(super) fn recheck(&self) -> Result<(), CustodyError> {
        recheck(self.owner, &self.paths, &self.descriptors, &self.identities)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        ffi::CString,
        os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    };
    #[test]
    fn exact_fictional_fixed_list_and_replacement_refusal() {
        if effective_owner().0 == 0 {
            return;
        }
        let root = std::env::temp_dir().join(format!(
            "userio-gmail-alias-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let dir = root.join("var/lib/universal-userio");
        fs::create_dir_all(&dir).unwrap();
        // Fictional protected chain must not depend on the host's umask.
        for path in [
            root.clone(),
            root.join("var"),
            root.join("var/lib"),
            dir.clone(),
        ] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let file = dir.join("gmail-accounts.txt");
        fs::write(&file, b"# fixture\nother\ngmail\ndefault\nDefault\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let path = CString::new(root.as_os_str().as_bytes()).unwrap();
        let fd = open_path_at(libc::AT_FDCWD, &path, true).unwrap();
        let observed = read_leaf(fd, &root).unwrap();
        assert_eq!(observed.aliases.ordered().len(), 4);
        assert!(observed.recheck().is_ok());
        // Lexical list retains its order, but the pinned child reserves the
        // exact lowercase selector. It must not be bound as a named mailbox.
        let aliases = observed.aliases.ordered();
        assert!(!observed.contains_selected_alias(&aliases[2]).unwrap());
        for index in [0, 1, 3] {
            assert!(observed.contains_selected_alias(&aliases[index]).unwrap());
        }
        fs::write(&file, b"gmail\ngmail\n").unwrap();
        assert!(observed.recheck().is_err());
        let fd = open_path_at(libc::AT_FDCWD, &path, true).unwrap();
        assert!(read_leaf(fd, &root).is_err());
        fs::remove_dir_all(&root).unwrap();
    }
}
