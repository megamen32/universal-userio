//! Shared exact protected default ConnectorSecrets source for retained connected accounts.
//! No account grant, raw export, provider or write.
#[path = "../../userio-native-server/src/protected_descriptor_primitives.rs"]
mod protected_descriptor_primitives;
use protected_descriptor_primitives::{effective_owner, open_path_at, Identity};
use std::{
    ffi::{CStr, CString},
    fs::{self, File, Metadata},
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    path::PathBuf,
};
pub(super) const ROOT: &str = "/var/lib/universal-userio/connected-secrets";
const PARTS: [&CStr; 4] = [c"var", c"lib", c"universal-userio", c"connected-secrets"];
const MAX_BYTES: u64 = 1024 * 1024;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    MissingBinding,
    Incompatible,
    Changed,
}
fn validate(meta: &Metadata, index: usize, owner: (u32, u32)) -> Result<(), Error> {
    let (uid, gid) = owner;
    let mode = meta.mode() & 0o7777;
    // Stronger supported deployment subset than legacy path checks.
    // Unknown UID/group patterns are not claimed equivalent.
    let valid = uid != 0
        && match index {
            0..=2 => meta.is_dir() && (meta.uid() == 0 || meta.uid() == uid) && mode & 0o022 == 0,
            3..=4 => meta.is_dir() && meta.uid() == uid && meta.gid() == gid && mode == 0o700,
            5 => {
                meta.is_file()
                    && meta.uid() == uid
                    && meta.gid() == gid
                    && mode == 0o600
                    && meta.nlink() == 1
                    && (1..=MAX_BYTES).contains(&meta.size())
            }
            _ => false,
        };
    if valid {
        Ok(())
    } else {
        Err(Error::MissingBinding)
    }
}
pub(super) struct ProtectedVault {
    owner: (u32, u32),
    paths: Vec<PathBuf>,
    descriptors: Vec<File>,
    identities: Vec<Identity>,
    leaf: CString,
}
impl ProtectedVault {
    pub(super) fn select(reference: &str) -> Result<Self, Error> {
        let key = reference
            .strip_prefix("connector:")
            .ok_or(Error::Incompatible)?;
        // Repeat exact reference grammar at the private descriptor boundary.
        if !(24..=64).contains(&key.len())
            || !key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        {
            return Err(Error::Incompatible);
        }
        // Reference was strictly parsed by same-store account producer.
        let leaf = CString::new(format!("{key}.json")).map_err(|_| Error::Incompatible)?;
        let owner = effective_owner();
        let mut paths = vec![PathBuf::from("/")];
        let mut descriptors =
            vec![open_path_at(libc::AT_FDCWD, c"/", true).map_err(|_| Error::MissingBinding)?];
        for part in PARTS
            .iter()
            .copied()
            .chain(std::iter::once(leaf.as_c_str()))
        {
            let directory = descriptors.len() < 5;
            let file = open_path_at(descriptors.last().unwrap().as_raw_fd(), part, directory)
                .map_err(|_| Error::MissingBinding)?;
            paths.push(
                paths
                    .last()
                    .unwrap()
                    .join(part.to_str().map_err(|_| Error::Incompatible)?),
            );
            descriptors.push(file);
        }
        let identities = descriptors
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let meta = f.metadata().map_err(|_| Error::MissingBinding)?;
                validate(&meta, i, owner)?;
                Ok(Identity::from(&meta))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let source = Self {
            owner,
            paths,
            descriptors,
            identities,
            leaf,
        };
        source.recheck()?;
        Ok(source)
    }
    pub(super) fn recheck(&self) -> Result<(), Error> {
        if effective_owner() != self.owner {
            return Err(Error::Changed);
        }
        for (i, ((path, fd), identity)) in self
            .paths
            .iter()
            .zip(&self.descriptors)
            .zip(&self.identities)
            .enumerate()
        {
            let pm = fs::symlink_metadata(path).map_err(|_| Error::MissingBinding)?;
            let fm = fd.metadata().map_err(|_| Error::MissingBinding)?;
            validate(&pm, i, self.owner)?;
            validate(&fm, i, self.owner)?;
            if Identity::from(&pm) != *identity || Identity::from(&fm) != *identity {
                return Err(Error::Changed);
            }
        }
        Ok(())
    }
    fn check_read_leaf(&self, file: &File) -> Result<(), Error> {
        let fm = file.metadata().map_err(|_| Error::MissingBinding)?;
        validate(&fm, 5, self.owner)?;
        if Identity::from(&fm) != self.identities[5] {
            return Err(Error::Changed);
        }
        self.recheck()
    }
    pub(super) fn read_record<T>(
        &self,
        decode: impl FnOnce(&[u8]) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.recheck()?;
        let flags =
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOCTTY;
        // SAFETY: retained exact parent directory, validated NUL-terminated
        // leaf, no creation; fd checked and transferred once.
        let fd =
            unsafe { libc::openat(self.descriptors[4].as_raw_fd(), self.leaf.as_ptr(), flags) };
        if fd < 0 {
            return Err(Error::MissingBinding);
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        self.check_read_leaf(&file)?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::MissingBinding)?;
        self.check_read_leaf(&file)?;
        if bytes.len() as u64 != self.identities[5].size || bytes.len() as u64 > MAX_BYTES {
            return Err(Error::Changed);
        }
        let decoded = decode(&bytes)?;
        self.check_read_leaf(&file)?;
        Ok(decoded)
    }
}
